//! S4 in-flight launch fencing (docs/123 §5.6) on the workflow service: two
//! service instances (hosts A and B) on one in-memory database, each with its own
//! `LeaseService`. B takes the lease over by clock (31 s after A's heartbeat).
//! Style follows docs/121 §4.1l (`two_driver_race_cannot_settle_a_newer_claim`).
use super::*;
use crate::models::orchestration_lease::{
    AcquireOutcome, LeaseOwner, LeaseOwnerKind, ORCHESTRATOR_PROTOCOL,
};
use crate::repository::LeaseRepository;
use crate::services::session_launch::LAUNCH_FENCED_UNCLEAN_MARKER;

fn lease_host(db: &Arc<Database>, id: &str, at: DateTime<Utc>) -> Arc<LeaseService> {
    Arc::new(LeaseService::with_clock(
        LeaseRepository::new(db.clone()),
        LeaseOwner {
            id: id.to_string(),
            kind: LeaseOwnerKind::Desktop,
            pid: 1,
            started_at: 0,
            protocol: ORCHESTRATOR_PROTOCOL,
        },
        Arc::new(move || at),
    ))
}

struct TwoHosts {
    f: Fixture,
    /// Host B's service on the same database (host A is `f.workflows`).
    b: WorkflowService,
    lease_a: Arc<LeaseService>,
    lease_b: Arc<LeaseService>,
    parent: String,
}

/// A holds the lease (epoch 1) and runs the workflow; B is a second host that
/// can take over at any time. Both enforce unless `enforce` is false.
fn two_hosts(enforce: bool) -> TwoHosts {
    let f = fixture();
    let t0 = Utc::now();
    let lease_a = lease_host(&f.db, "host-a", t0);
    let lease_b = lease_host(&f.db, "host-b", t0 + chrono::Duration::seconds(31));
    assert!(matches!(
        lease_a.acquire().unwrap(),
        AcquireOutcome::Acquired(_)
    ));
    f.workflows.set_lease(Some(WorkflowLease {
        service: lease_a.clone(),
        enforce,
    }));
    let b = WorkflowService::new(Arc::new(WorkflowRepository::new(f.db.clone())));
    b.set_lease(Some(WorkflowLease {
        service: lease_b.clone(),
        enforce,
    }));
    let parent = binding(&f, None, None).id;
    create(
        &f,
        &parent,
        json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    TwoHosts {
        f,
        b,
        lease_a,
        lease_b,
        parent,
    }
}

impl TwoHosts {
    /// A claims the task and records its receipt as the durable dispatcher does
    /// (child binding with receipt metadata, then `bind_receipt` with the launch
    /// fence) — i.e. A is now inside `create_session`.
    fn a_launching(&self) -> (DispatchJob, TaskBinding) {
        let mut job = self
            .f
            .workflows
            .advance(&self.parent, &self.f.bindings)
            .unwrap()
            .unwrap()
            .jobs
            .remove(0);
        assert_eq!(job.lease_epoch, Some(1));
        assert!(self.f.workflows.renew_claim(&mut job).unwrap());
        let child = binding(&self.f, Some(&self.parent), Some(job.receipt_metadata()));
        let fence = self.f.workflows.launch_fence(&job).expect("launch fence");
        assert_eq!(
            self.f
                .workflows
                .bind_receipt(&job.receipt_metadata(), &child.id, Some(&fence))
                .unwrap(),
            Some(true)
        );
        (job, child)
    }

    fn b_takes_over(&self) {
        match self.lease_b.acquire().unwrap() {
            AcquireOutcome::Acquired(grant) => {
                assert!(grant.took_over_expired);
                assert_eq!(grant.fence.epoch, 2);
            }
            other => panic!("B could not take over: {other:?}"),
        }
    }

    fn claim(&self) -> ClaimedTask {
        self.f
            .workflows
            .repo
            .claimed_tasks()
            .unwrap()
            .into_iter()
            .find(|claim| claim.task_key == "x")
            .expect("still claimed")
    }

    fn task(&self) -> WorkflowTask {
        task_of(&self.f, &self.parent, "x")
    }

    fn fail_child(&self, child: &str, summary: &str) {
        self.f
            .bindings
            .update(
                child,
                UpdateTaskBindingRequest {
                    status: Some(TaskBindingStatus::Failed),
                    completion_summary: Some(summary.to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
    }

    fn launch_started(&self) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(self.claim().launch_started_at.as_deref().unwrap())
            .unwrap()
            .with_timezone(&Utc)
    }
}

/// The receipt CAS records the launching host's epoch and the receipt time; a
/// second bind of the same receipt keeps the first values.
#[test]
fn bind_receipt_records_the_launch_epoch_in_the_same_write() {
    let h = two_hosts(true);
    let (job, child) = h.a_launching();
    let claim = h.claim();
    assert_eq!(claim.receipt_binding_id.as_deref(), Some(child.id.as_str()));
    assert_eq!(claim.launch_epoch, Some(1));
    let started = h.launch_started();
    assert!((Utc::now() - started).num_seconds().abs() < 60);
    // Idempotent repeat (same binding) leaves the launch columns alone.
    h.f.db
        .connection()
        .unwrap()
        .execute(
            "UPDATE workflow_tasks SET launch_started_at = '2000-01-01T00:00:00+00:00'",
            [],
        )
        .unwrap();
    let fence = h.f.workflows.launch_fence(&job).unwrap();
    assert_eq!(
        h.f.workflows
            .bind_receipt(&job.receipt_metadata(), &child.id, Some(&fence))
            .unwrap(),
        Some(true)
    );
    assert_eq!(
        h.claim().launch_started_at.as_deref(),
        Some("2000-01-01T00:00:00+00:00")
    );
}

/// With enforcement, every write of A's job is fenced once B holds the lease:
/// renewal, receipt, settle. A also stops claiming and driving.
#[test]
fn a_host_that_lost_the_lease_cannot_renew_bind_or_settle() {
    let h = two_hosts(true);
    let mut job =
        h.f.workflows
            .advance(&h.parent, &h.f.bindings)
            .unwrap()
            .unwrap()
            .jobs
            .remove(0);
    h.b_takes_over();
    let generation = job.claim_generation;
    assert!(
        !h.f.workflows.renew_claim(&mut job).unwrap(),
        "renew fenced"
    );
    assert_eq!(job.claim_generation, generation);
    let child = binding(&h.f, Some(&h.parent), Some(job.receipt_metadata()));
    let fence = h.f.workflows.launch_fence(&job).unwrap();
    assert_eq!(
        h.f.workflows
            .bind_receipt(&job.receipt_metadata(), &child.id, Some(&fence))
            .unwrap(),
        Some(false),
        "receipt fenced"
    );
    assert!(!h.f.workflows.dispatch_failed(&job, "x").unwrap());
    assert!(!h.f.workflows.dispatch_succeeded(&job, &child.id).unwrap());
    assert_eq!(h.task().status, WorkflowTaskStatus::Claimed);
    assert_eq!(h.claim().receipt_binding_id, None);

    // A's heartbeat fails, its cached fence goes: no driving, no claiming.
    assert!(!h.lease_a.heartbeat().unwrap());
    assert!(!h.f.workflows.may_drive());
    assert!(h.b.may_drive());
    assert_eq!(
        h.f.workflows
            .startup_recovery_mode(RecoveryMode::ExclusiveStartup),
        RecoveryMode::Shared
    );
}

/// Enforcement off (the desktop default): the same takeover changes nothing —
/// every write lands as today, the driver keeps driving, startup stays exclusive.
#[test]
fn enforce_off_writes_and_decides_exactly_as_before() {
    let h = two_hosts(false);
    let (job, child) = h.a_launching();
    h.b_takes_over();
    assert!(!h.lease_a.heartbeat().unwrap());
    assert!(h.f.workflows.may_drive());
    assert_eq!(
        h.f.workflows
            .startup_recovery_mode(RecoveryMode::ExclusiveStartup),
        RecoveryMode::ExclusiveStartup
    );
    // Shared recovery on B: receipt without session fails at once (old rule).
    h.b.recover_claims_at(&h.f.bindings, Utc::now(), RecoveryMode::Shared)
        .unwrap();
    assert_eq!(h.task().status, WorkflowTaskStatus::Failed);
    // A's late settle hits the generation CAS only (already settled by B).
    assert!(!h.f.workflows.dispatch_succeeded(&job, &child.id).unwrap());

    // And with no takeover, A's own job settles unfenced.
    let h = two_hosts(false);
    let (job, child) = h.a_launching();
    assert!(h.f.workflows.dispatch_succeeded(&job, &child.id).unwrap());
    assert_eq!(h.task().status, WorkflowTaskStatus::Running);
}

/// The S4 wait rule: B (Shared, enforcing) sees A's receipt without a session
/// from epoch 1 while it holds epoch 2. Inside the window it waits; after it,
/// the old rule fails the claim.
#[test]
fn shared_recovery_waits_for_another_epochs_launch_then_falls_back() {
    let h = two_hosts(true);
    let (_job, _child) = h.a_launching();
    h.b_takes_over();
    let started = h.launch_started();

    for now in [
        started,
        started + chrono::Duration::seconds(60),
        started + in_flight_launch_window() - chrono::Duration::seconds(1),
    ] {
        let report =
            h.b.recover_claims_at(&h.f.bindings, now, RecoveryMode::Shared)
                .unwrap();
        assert!(report.settled.is_empty(), "waited at {now}");
        assert_eq!(h.task().status, WorkflowTaskStatus::Claimed);
    }

    // ExclusiveStartup never waits (only Shared has the rule).
    let other = two_hosts(true);
    other.a_launching();
    other.b_takes_over();
    other
        .b
        .recover_claims_at(
            &other.f.bindings,
            Utc::now(),
            RecoveryMode::ExclusiveStartup,
        )
        .unwrap();
    assert_eq!(other.task().status, WorkflowTaskStatus::Failed);

    // After the window: the old rule.
    h.b.recover_claims_at(
        &h.f.bindings,
        started + in_flight_launch_window(),
        RecoveryMode::Shared,
    )
    .unwrap();
    let task = h.task();
    assert_eq!(task.status, WorkflowTaskStatus::Failed);
    assert_eq!(task.error.as_deref(), Some("interrupted during launch"));
}

/// The rule only covers another epoch: a receipt from the recovering host's own
/// epoch, or one without an epoch (pre-S4 rows, unfenced launches), keeps the
/// old rule.
#[test]
fn the_wait_rule_needs_a_different_recorded_epoch() {
    let h = two_hosts(true);
    let (_job, _child) = h.a_launching();
    // A recovers its own epoch-1 receipt in Shared mode: old rule.
    h.f.workflows
        .recover_claims_at(&h.f.bindings, Utc::now(), RecoveryMode::Shared)
        .unwrap();
    assert_eq!(h.task().status, WorkflowTaskStatus::Failed);

    let h = two_hosts(true);
    h.a_launching();
    h.b_takes_over();
    h.f.db
        .connection()
        .unwrap()
        .execute("UPDATE workflow_tasks SET launch_epoch = NULL", [])
        .unwrap();
    h.b.recover_claims_at(&h.f.bindings, Utc::now(), RecoveryMode::Shared)
        .unwrap();
    assert_eq!(h.task().status, WorkflowTaskStatus::Failed);
}

/// A receipt failed by a fenced launch (no session, clean marker) is released at
/// once — even inside the wait window — and re-dispatched with a fresh receipt.
/// An unclean marker (kill failed) is not: that waits, then fails.
#[test]
fn a_fenced_receipt_is_released_and_redispatched() {
    let h = two_hosts(true);
    let (_job, child) = h.a_launching();
    h.b_takes_over();
    h.fail_child(
        &child.id,
        "错误: [LAUNCH_FENCED] epoch=1 launch fenced after_create: lost; session s1 killed and exited",
    );
    let report =
        h.b.recover_claims_at(&h.f.bindings, Utc::now(), RecoveryMode::Shared)
            .unwrap();
    assert_eq!(report.settled, std::slice::from_ref(&h.parent));
    let task = h.task();
    assert_eq!(task.status, WorkflowTaskStatus::Pending);
    assert_eq!(task.binding_id, None);

    // B re-dispatches: new claim under epoch 2, new receipt accepted.
    let mut job =
        h.b.advance(&h.parent, &h.f.bindings)
            .unwrap()
            .unwrap()
            .jobs
            .remove(0);
    assert_eq!(job.lease_epoch, Some(2));
    assert!(h.b.renew_claim(&mut job).unwrap());
    let second = binding(&h.f, Some(&h.parent), Some(job.receipt_metadata()));
    let fence = h.b.launch_fence(&job).unwrap();
    assert_eq!(
        h.b.bind_receipt(&job.receipt_metadata(), &second.id, Some(&fence))
            .unwrap(),
        Some(true)
    );
    assert_eq!(h.claim().launch_epoch, Some(2));
    assert!(h.b.dispatch_succeeded(&job, &second.id).unwrap());
    assert_eq!(h.task().binding_id.as_deref(), Some(second.id.as_str()));

    let h = two_hosts(true);
    let (_job, child) = h.a_launching();
    h.b_takes_over();
    h.fail_child(
        &child.id,
        &format!("错误: {LAUNCH_FENCED_UNCLEAN_MARKER} epoch=1 launch fenced after_create: lost; session s1 not confirmed dead: x"),
    );
    h.b.recover_claims_at(&h.f.bindings, Utc::now(), RecoveryMode::Shared)
        .unwrap();
    assert_eq!(
        h.task().status,
        WorkflowTaskStatus::Claimed,
        "unclean waits"
    );
}

/// Recovery by a host that does not hold the lease settles nothing (enforcing).
#[test]
fn recovery_without_the_lease_settles_nothing() {
    let h = two_hosts(true);
    h.a_launching();
    // B never acquired: no fence. Even ExclusiveStartup must not settle.
    h.b.recover_claims_at(&h.f.bindings, Utc::now(), RecoveryMode::ExclusiveStartup)
        .unwrap();
    assert_eq!(h.task().status, WorkflowTaskStatus::Claimed);
}

#[test]
fn launch_may_be_in_flight_decision_table() {
    let now = Utc::now();
    let at = |seconds: i64| (now - chrono::Duration::seconds(seconds)).to_rfc3339();
    let window = in_flight_launch_window().num_seconds();
    let fresh = at(5);
    assert!(launch_may_be_in_flight(Some(1), Some(&fresh), Some(2), now));
    assert!(!launch_may_be_in_flight(
        Some(2),
        Some(&fresh),
        Some(2),
        now
    ));
    assert!(!launch_may_be_in_flight(None, Some(&fresh), Some(2), now));
    assert!(!launch_may_be_in_flight(Some(1), Some(&fresh), None, now));
    assert!(!launch_may_be_in_flight(Some(1), None, Some(2), now));
    assert!(!launch_may_be_in_flight(
        Some(1),
        Some("garbage"),
        Some(2),
        now
    ));
    let edge = at(window - 1);
    assert!(launch_may_be_in_flight(Some(1), Some(&edge), Some(2), now));
    let expired = at(window);
    assert!(!launch_may_be_in_flight(
        Some(1),
        Some(&expired),
        Some(2),
        now
    ));
    // A little in the future (clock went back) still waits; far future does not.
    let soon = (now + chrono::Duration::seconds(30)).to_rfc3339();
    assert!(launch_may_be_in_flight(Some(1), Some(&soon), Some(2), now));
    let far = (now + chrono::Duration::hours(1)).to_rfc3339();
    assert!(!launch_may_be_in_flight(Some(1), Some(&far), Some(2), now));
    // The window covers a second create and the readiness wait.
    assert_eq!(window, 50 + 50 + 10 + 30);
}

/// A host whose cached fence is stale (taken over, its next heartbeat not run
/// yet) still believes it may drive; the claim itself is fenced in SQL, so it
/// claims nothing, and the task stays pending for the new holder.
#[test]
fn a_stale_cached_fence_cannot_claim() {
    let h = two_hosts(true);
    h.b_takes_over();
    assert!(h.f.workflows.may_drive(), "A's cache still says epoch 1");
    let outcome =
        h.f.workflows
            .advance(&h.parent, &h.f.bindings)
            .unwrap()
            .unwrap();
    assert!(outcome.jobs.is_empty());
    assert_eq!(h.task().status, WorkflowTaskStatus::Pending);
    let job =
        h.b.advance(&h.parent, &h.f.bindings)
            .unwrap()
            .unwrap()
            .jobs
            .remove(0);
    assert_eq!(job.lease_epoch, Some(2));
}

/// Review SHOULD-FIX 4: only canonical clean evidence for the receipt's own launch
/// epoch releases a fenced receipt, and only while enforcing.
#[test]
fn fenced_evidence_must_be_canonical_for_the_receipt_epoch_and_enforced() {
    for summary in [
        // The marker quoted inside other text.
        "错误: launch failed: worker printed [LAUNCH_FENCED] epoch=1 x",
        // Another launch's epoch.
        "错误: [LAUNCH_FENCED] epoch=7 launch fenced after_create: lost; session s1 killed and exited",
        // No epoch (pre-review format).
        "错误: [LAUNCH_FENCED] launch fenced after_create: lost; session s1 killed",
    ] {
        let h = two_hosts(true);
        let (_job, child) = h.a_launching();
        h.b_takes_over();
        h.fail_child(&child.id, summary);
        h.b.recover_claims_at(&h.f.bindings, Utc::now(), RecoveryMode::Shared)
            .unwrap();
        assert_eq!(h.task().status, WorkflowTaskStatus::Claimed, "{summary}");
    }

    // Enforcement off: even canonical evidence decides as before S4 (fail).
    let h = two_hosts(false);
    let (_job, child) = h.a_launching();
    h.fail_child(
        &child.id,
        "错误: [LAUNCH_FENCED] epoch=1 launch fenced after_create: lost; session s1 killed and exited",
    );
    h.f.workflows
        .recover_claims_at(&h.f.bindings, Utc::now(), RecoveryMode::ExclusiveStartup)
        .unwrap();
    assert_eq!(h.task().status, WorkflowTaskStatus::Failed);
}

impl TwoHosts {
    /// A claims and creates its child with the stamped metadata the durable
    /// dispatcher writes, but has not bound the receipt yet.
    fn a_created_child(&self) -> (DispatchJob, TaskBinding) {
        let mut job = self
            .f
            .workflows
            .advance(&self.parent, &self.f.bindings)
            .unwrap()
            .unwrap()
            .jobs
            .remove(0);
        assert!(self.f.workflows.renew_claim(&mut job).unwrap());
        let metadata = self.f.workflows.receipt_metadata(&job);
        assert_eq!(metadata["workflowTask"]["leaseEpoch"], json!(1));
        let child = binding(&self.f, Some(&self.parent), Some(metadata));
        (job, child)
    }
}

/// Review MUST-FIX 3: B takes over after A created its child but before A's
/// receipt CAS. A's fenced bind fails; B must return the task to pending (and
/// re-dispatch it), not pin the child as a legacy receipt and fail the task.
#[test]
fn a_takeover_before_the_receipt_cas_returns_the_task_to_pending() {
    let h = two_hosts(true);
    let (job, child) = h.a_created_child();
    h.b_takes_over();
    let fence = h.f.workflows.launch_fence(&job).unwrap();
    assert_eq!(
        h.f.workflows
            .bind_receipt(
                &h.f.workflows.receipt_metadata(&job),
                &child.id,
                Some(&fence)
            )
            .unwrap(),
        Some(false),
        "A's fenced bind loses"
    );
    h.fail_child(&child.id, "错误: claim lost before launch");
    let report =
        h.b.recover_claims_at(&h.f.bindings, Utc::now(), RecoveryMode::Shared)
            .unwrap();
    assert_eq!(report.settled, std::slice::from_ref(&h.parent));
    let task = h.task();
    assert_eq!(task.status, WorkflowTaskStatus::Pending);
    assert_eq!(task.binding_id, None);
    let job =
        h.b.advance(&h.parent, &h.f.bindings)
            .unwrap()
            .unwrap()
            .jobs
            .remove(0);
    assert_eq!(job.lease_epoch, Some(2), "B re-dispatches");

    // A crashed before binding (child never failed): released too, child failed.
    let h = two_hosts(true);
    let (_job, child) = h.a_created_child();
    h.b_takes_over();
    h.b.recover_claims_at(&h.f.bindings, Utc::now(), RecoveryMode::Shared)
        .unwrap();
    assert_eq!(h.task().status, WorkflowTaskStatus::Pending);
    let orphan = h.f.bindings.get(&child.id).unwrap().unwrap();
    assert_eq!(orphan.status, TaskBindingStatus::Failed);
    assert!(is_workflow_recovery_owned(&orphan));
}

/// Our own epoch's uncommitted child may still be bound by our dispatcher: the
/// age rule applies and it is not pinned. A legacy child (no stamp) keeps the
/// pre-S4 rule: pinned and failed.
#[test]
fn uncommitted_children_of_our_epoch_and_legacy_children_keep_their_rules() {
    let h = two_hosts(true);
    let (job, child) = h.a_created_child();
    h.f.workflows
        .recover_claims_at(&h.f.bindings, Utc::now(), RecoveryMode::Shared)
        .unwrap();
    assert_eq!(h.task().status, WorkflowTaskStatus::Claimed);
    assert_eq!(h.claim().receipt_binding_id, None, "not pinned");
    let fence = h.f.workflows.launch_fence(&job).unwrap();
    assert_eq!(
        h.f.workflows
            .bind_receipt(
                &h.f.workflows.receipt_metadata(&job),
                &child.id,
                Some(&fence)
            )
            .unwrap(),
        Some(true),
        "our dispatcher still binds it"
    );

    let h = two_hosts(true);
    let mut job =
        h.f.workflows
            .advance(&h.parent, &h.f.bindings)
            .unwrap()
            .unwrap()
            .jobs
            .remove(0);
    assert!(h.f.workflows.renew_claim(&mut job).unwrap());
    let legacy = binding(&h.f, Some(&h.parent), Some(job.receipt_metadata()));
    h.fail_child(&legacy.id, "错误: boom");
    h.b_takes_over();
    h.b.recover_claims_at(&h.f.bindings, Utc::now(), RecoveryMode::Shared)
        .unwrap();
    assert_eq!(h.task().status, WorkflowTaskStatus::Failed);
    assert_eq!(h.task().binding_id.as_deref(), Some(legacy.id.as_str()));
}

#[test]
fn workflow_recovery_owns_fenced_and_orphaned_children_only() {
    let h = two_hosts(true);
    let (_job, child) = h.a_launching();
    let owned = |summary: &str| {
        h.fail_child(&child.id, summary);
        is_workflow_recovery_owned(&h.f.bindings.get(&child.id).unwrap().unwrap())
    };
    assert!(owned(
        "错误: [LAUNCH_FENCED] epoch=1 launch fenced before_create: x"
    ));
    assert!(owned(&format!("{LAUNCH_FENCED_UNCLEAN_MARKER} epoch=1 x")));
    assert!(owned("workflow receipt never committed (x)"));
    assert!(!owned("错误: worker crashed"));
    let plain = binding(&h.f, None, None);
    h.fail_child(&plain.id, "错误: [LAUNCH_FENCED] epoch=1 x");
    assert!(!is_workflow_recovery_owned(
        &h.f.bindings.get(&plain.id).unwrap().unwrap()
    ));
}
