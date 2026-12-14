use super::*;
use crate::models::task_binding::{CreateTaskBindingRequest, UpdateTaskBindingRequest};
use crate::repository::{Database, TaskBindingRepository};
use std::sync::Mutex;

struct Fixture {
    db: Arc<Database>,
    bindings: TaskBindingService,
    workflows: WorkflowService,
    woken: Arc<Mutex<Vec<String>>>,
}

fn fixture() -> Fixture {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let workflows = WorkflowService::new(Arc::new(WorkflowRepository::new(db.clone())));
    let woken = Arc::new(Mutex::new(Vec::new()));
    let sink = woken.clone();
    workflows.set_waker(Arc::new(move |id: &str| {
        sink.lock().unwrap().push(id.to_string())
    }));
    Fixture {
        db: db.clone(),
        bindings: TaskBindingService::new(Arc::new(TaskBindingRepository::new(db))),
        workflows,
        woken,
    }
}

/// Set the claim time of a claimed task (`None`: every claimed task).
fn set_claimed_at(f: &Fixture, key: Option<&str>, token: &str) {
    f.db.connection()
        .unwrap()
        .execute(
            "UPDATE workflow_tasks SET claimed_at = ?1
             WHERE status = 'claimed' AND (?2 IS NULL OR task_key = ?2)",
            rusqlite::params![token, key],
        )
        .unwrap();
}

fn minutes_ago(minutes: i64) -> String {
    (Utc::now() - chrono::Duration::minutes(minutes)).to_rfc3339()
}

fn task_of(f: &Fixture, id: &str, key: &str) -> WorkflowTask {
    f.workflows
        .get(id)
        .unwrap()
        .unwrap()
        .stages
        .iter()
        .flat_map(|stage| stage.tasks.clone())
        .find(|task| task.key == key)
        .unwrap()
}

fn with_session(f: &Fixture, id: &str) {
    f.bindings
        .update(
            id,
            UpdateTaskBindingRequest {
                session_id: Some("pty-live".into()),
                ..Default::default()
            },
        )
        .unwrap();
}

fn binding(f: &Fixture, parent: Option<&str>, metadata: Option<Value>) -> TaskBinding {
    f.bindings
        .create(CreateTaskBindingRequest {
            title: "t".into(),
            role: None,
            parent_id: parent.map(str::to_string),
            plan_path: None,
            normalized_plan_path: None,
            prompt: None,
            session_id: None,
            resume_id: None,
            pane_id: None,
            tab_id: None,
            todo_id: None,
            project_path: "/repo".into(),
            workspace_name: None,
            cli_tool: None,
            worker_kind: None,
            metadata,
        })
        .unwrap()
}

fn create(f: &Fixture, parent: &str, stages: Value) -> Workflow {
    f.workflows
        .create(serde_json::from_value(json!({"workflowId": parent, "stages": stages})).unwrap())
        .unwrap()
}

/// What the orchestrator driver does for one job: child binding with receipt, then settle.
fn run_job(f: &Fixture, job: &DispatchJob, with_session: bool) -> TaskBinding {
    let child = binding(f, Some(&job.workflow_id), Some(job.receipt_metadata()));
    if with_session {
        f.bindings
            .update(
                &child.id,
                UpdateTaskBindingRequest {
                    session_id: Some(format!("pty-{}", job.task_key)),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    f.workflows.dispatch_succeeded(job, &child.id).unwrap();
    child
}

fn complete(f: &Fixture, id: &str, result: Option<Value>) {
    f.bindings
        .update(
            id,
            UpdateTaskBindingRequest {
                status: Some(TaskBindingStatus::Completed),
                completion_summary: Some("ok".into()),
                metadata: result.map(|result| json!({"result": result})),
                ..Default::default()
            },
        )
        .unwrap();
}

#[test]
fn end_to_end_with_approval_and_structured_result_flow() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([
            {"key": "plan", "tasks": [{"key": "api", "prompt": "design",
                "resultSchema": {"type": "object", "required": ["files"]}}]},
            {"key": "impl", "requiresApproval": true,
             "tasks": [{"key": "rust", "prompt": "implement {{stages.plan.api}}"}]}
        ]),
    );
    assert_eq!(f.woken.lock().unwrap().as_slice(), [parent.id.clone()]);

    let first = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert_eq!(first.jobs.len(), 1);
    let child = run_job(&f, &first.jobs[0], true);

    // A second advance before the child finishes dispatches nothing (idempotent).
    let idle = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert!(idle.jobs.is_empty());

    complete(&f, &child.id, Some(json!({"files": ["api.rs"]})));
    let gated = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert_eq!(gated.entered_approval, Some(1));
    assert!(gated.jobs.is_empty());
    assert_eq!(gated.workflow.status, WorkflowStatus::WaitingApproval);

    let approved = f
        .workflows
        .approve_stage(&parent.id, StageSelector::Key("impl".into()), "desktop")
        .unwrap();
    assert!(approved.stages[1].approved_at.is_some());
    let second = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert_eq!(second.jobs.len(), 1);
    assert_eq!(second.jobs[0].prompt, r#"implement {"files":["api.rs"]}"#);
    let impl_child = run_job(&f, &second.jobs[0], true);
    complete(&f, &impl_child.id, None);
    let done = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert_eq!(done.workflow.status, WorkflowStatus::Done);
}

#[test]
fn terminal_observer_fires_for_children_only() {
    let f = fixture();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    f.bindings
        .set_terminal_observer(Arc::new(move |binding: &TaskBinding| {
            sink.lock().unwrap().push(binding.id.clone())
        }));
    let parent = binding(&f, None, None);
    let child = binding(&f, Some(&parent.id), None);
    complete(&f, &parent.id, None);
    f.bindings
        .update(
            &child.id,
            UpdateTaskBindingRequest {
                progress: Some(10),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(seen.lock().unwrap().is_empty());
    complete(&f, &child.id, None);
    assert_eq!(seen.lock().unwrap().as_slice(), [child.id]);
}

#[test]
fn recovery_adopts_releases_or_fails_claimed_tasks() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [
            {"key": "launched", "prompt": "a"},
            {"key": "never", "prompt": "b"},
            {"key": "half", "prompt": "c"}
        ]}]),
    );
    // Simulate a crash: all three claimed, receipts in various states, nothing settled.
    let outcome = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert_eq!(outcome.jobs.len(), 3);
    let launched = binding(
        &f,
        Some(&parent.id),
        Some(outcome.jobs[0].receipt_metadata()),
    );
    f.bindings
        .update(
            &launched.id,
            UpdateTaskBindingRequest {
                session_id: Some("pty-1".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let half = binding(
        &f,
        Some(&parent.id),
        Some(outcome.jobs[2].receipt_metadata()),
    );
    // An unrelated sibling with a receipt for another workflow must not be adopted.
    binding(
        &f,
        Some(&parent.id),
        Some(json!({"workflowTask": {"workflowId": "other", "stageIndex": 0, "taskKey": "never"}})),
    );

    // Restart: nothing may be re-dispatched before recovery.
    let touched = f
        .workflows
        .recover_claims(&f.bindings, RecoveryMode::ExclusiveStartup)
        .unwrap()
        .settled;
    assert_eq!(touched, [parent.id.clone()]);
    let workflow = f.workflows.get(&parent.id).unwrap().unwrap();
    let tasks = &workflow.stages[0].tasks;
    assert_eq!(tasks[0].status, WorkflowTaskStatus::Running);
    assert_eq!(tasks[0].binding_id.as_deref(), Some(launched.id.as_str()));
    assert_eq!(tasks[1].status, WorkflowTaskStatus::Pending);
    assert_eq!(tasks[2].status, WorkflowTaskStatus::Failed);
    assert_eq!(tasks[2].binding_id.as_deref(), Some(half.id.as_str()));

    // After recovery the stage fails (task 'half'), so 'never' is not dispatched either.
    let after = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert!(after.jobs.is_empty());
    assert_eq!(after.workflow.status, WorkflowStatus::Failed);
}

#[test]
fn recovery_redispatches_only_unreceipted_tasks_and_keeps_done_stages() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([
            {"key": "a", "tasks": [{"key": "x", "prompt": "x"}]},
            {"key": "b", "tasks": [{"key": "y", "prompt": "y"}]}
        ]),
    );
    let first = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    let child = run_job(&f, &first.jobs[0], true);
    complete(&f, &child.id, None);
    let second = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert_eq!(second.jobs[0].task_key, "y");
    // Crash right after the claim, before any binding existed; restart.
    f.workflows
        .recover_claims(&f.bindings, RecoveryMode::ExclusiveStartup)
        .unwrap();
    let resumed = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert_eq!(resumed.jobs.len(), 1);
    assert_eq!(resumed.jobs[0].task_key, "y");
    assert_eq!(resumed.workflow.stages[0].status, WorkflowStageStatus::Done);
}

#[test]
fn dispatch_failure_fails_the_workflow() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "a", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    let first = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    f.workflows
        .dispatch_failed(&first.jobs[0], "project not registered")
        .unwrap();
    let after = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert_eq!(after.workflow.status, WorkflowStatus::Failed);
    assert!(after.workflow.stages[0]
        .error
        .as_deref()
        .unwrap()
        .contains("project not registered"));
}

#[test]
fn deleting_the_parent_fails_the_workflow() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "a", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    f.bindings.delete(&parent.id).unwrap();
    let after = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert_eq!(after.workflow.status, WorkflowStatus::Failed);
    assert!(after.jobs.is_empty());
}

#[test]
fn claim_recovery_decision_table() {
    let f = fixture();
    let mut receipt = binding(&f, None, None);
    let ages = [ClaimAge::Fresh, ClaimAge::Stale, ClaimAge::Untrusted];
    assert_eq!(
        claim_recovery(None, ClaimAge::Stale),
        ClaimRecovery::Release
    );
    assert_eq!(claim_recovery(None, ClaimAge::Fresh), ClaimRecovery::Wait);
    assert_eq!(
        claim_recovery(None, ClaimAge::Untrusted),
        ClaimRecovery::Rearm
    );
    // Receipt evidence is never blocked by age.
    for age in ages {
        assert_eq!(
            claim_recovery(Some(&receipt), age),
            ClaimRecovery::Fail(receipt.id.clone())
        );
    }
    receipt.session_id = Some(String::new());
    assert_eq!(
        claim_recovery(Some(&receipt), ClaimAge::Fresh),
        ClaimRecovery::Fail(receipt.id.clone())
    );
    receipt.session_id = Some("pty".into());
    for age in ages {
        assert_eq!(
            claim_recovery(Some(&receipt), age),
            ClaimRecovery::Adopt(receipt.id.clone())
        );
    }
}

/// docs/121 3.1b timestamp policy, pinned with literal durations.
#[test]
fn claim_age_policy_bounds_skew_and_distrusts_garbage() {
    let now = DateTime::parse_from_rfc3339("2026-01-01T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let at = |offset_secs: i64| (now + chrono::Duration::seconds(offset_secs)).to_rfc3339();
    assert_eq!(claim_age(Some(&at(0)), now), ClaimAge::Fresh);
    assert_eq!(claim_age(Some(&at(-599)), now), ClaimAge::Fresh);
    assert_eq!(claim_age(Some(&at(-600)), now), ClaimAge::Stale);
    assert_eq!(claim_age(Some(&at(-86_400)), now), ClaimAge::Stale);
    // Up to two minutes ahead is clock skew; beyond that the token is not trusted.
    assert_eq!(claim_age(Some(&at(120)), now), ClaimAge::Fresh);
    assert_eq!(claim_age(Some(&at(121)), now), ClaimAge::Untrusted);
    assert_eq!(claim_age(Some(&at(86_400)), now), ClaimAge::Untrusted);
    assert_eq!(claim_age(None, now), ClaimAge::Untrusted);
    assert_eq!(claim_age(Some(""), now), ClaimAge::Untrusted);
    assert_eq!(claim_age(Some("yesterday"), now), ClaimAge::Untrusted);
    // Nanosecond tokens and other offsets parse.
    assert_eq!(
        claim_age(Some("2026-01-01T13:59:00.123456789+02:00"), now),
        ClaimAge::Fresh
    );
}

/// Item 1: a live receipt is adopted and a sessionless one failed at once, even
/// for a claim taken a moment ago; only a claim without receipt waits.
#[test]
fn receipts_settle_at_once_and_only_receiptless_claims_wait_until_stale() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [
            {"key": "live", "prompt": "a"},
            {"key": "dead", "prompt": "b"},
            {"key": "none", "prompt": "c"}
        ]}]),
    );
    let outcome = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    let live = binding(
        &f,
        Some(&parent.id),
        Some(outcome.jobs[0].receipt_metadata()),
    );
    with_session(&f, &live.id);
    let dead = binding(
        &f,
        Some(&parent.id),
        Some(outcome.jobs[1].receipt_metadata()),
    );

    let touched = f
        .workflows
        .recover_claims(&f.bindings, RecoveryMode::Shared)
        .unwrap();
    assert_eq!(touched.settled, [parent.id.as_str()]);
    let adopted = task_of(&f, &parent.id, "live");
    assert_eq!(adopted.status, WorkflowTaskStatus::Running);
    assert_eq!(adopted.binding_id.as_deref(), Some(live.id.as_str()));
    let failed = task_of(&f, &parent.id, "dead");
    assert_eq!(failed.status, WorkflowTaskStatus::Failed);
    assert_eq!(failed.binding_id.as_deref(), Some(dead.id.as_str()));
    assert_eq!(
        task_of(&f, &parent.id, "none").status,
        WorkflowTaskStatus::Claimed,
        "a fresh claim without receipt may still be launching"
    );

    let later = Utc::now() + chrono::Duration::minutes(9);
    assert!(f
        .workflows
        .recover_claims_at(&f.bindings, later, RecoveryMode::Shared)
        .unwrap()
        .settled
        .is_empty());
    let stale = Utc::now() + chrono::Duration::minutes(11);
    assert_eq!(
        f.workflows
            .recover_claims_at(&f.bindings, stale, RecoveryMode::Shared)
            .unwrap()
            .settled,
        [parent.id.as_str()]
    );
    assert_eq!(
        task_of(&f, &parent.id, "none").status,
        WorkflowTaskStatus::Pending
    );
}

/// Item 2: a claim inside a workflow that already ended is still settled.
#[test]
fn recovery_settles_claims_in_terminal_workflows() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [
            {"key": "bad", "prompt": "a"},
            {"key": "slow", "prompt": "b"},
            {"key": "lost", "prompt": "c"}
        ]}]),
    );
    let outcome = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    f.workflows
        .dispatch_failed(&outcome.jobs[0], "boom")
        .unwrap();
    let failed = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert_eq!(failed.workflow.status, WorkflowStatus::Failed);
    let slow = binding(
        &f,
        Some(&parent.id),
        Some(outcome.jobs[1].receipt_metadata()),
    );
    with_session(&f, &slow.id);
    set_claimed_at(&f, Some("lost"), &minutes_ago(11));

    assert_eq!(
        f.workflows
            .recover_claims(&f.bindings, RecoveryMode::Shared)
            .unwrap()
            .settled,
        [parent.id.as_str()]
    );
    let adopted = task_of(&f, &parent.id, "slow");
    assert_eq!(adopted.status, WorkflowTaskStatus::Running);
    assert_eq!(adopted.binding_id.as_deref(), Some(slow.id.as_str()));
    assert_eq!(
        task_of(&f, &parent.id, "lost").status,
        WorkflowTaskStatus::Pending
    );
}

/// Item 6: recovery reads claimed rows directly, not the capped UI listing.
#[test]
fn recovery_finds_claims_beyond_the_listing_limit() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    let outcome = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    let receipt = binding(
        &f,
        Some(&parent.id),
        Some(outcome.jobs[0].receipt_metadata()),
    );
    with_session(&f, &receipt.id);
    for index in 0..200 {
        create(
            &f,
            &format!("busy-{index}"),
            json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
        );
    }
    f.db.connection()
        .unwrap()
        .execute(
            "UPDATE workflows SET updated_at = '2000-01-01T00:00:00+00:00' WHERE id = ?1",
            [&parent.id],
        )
        .unwrap();
    assert!(!f
        .workflows
        .list(true, 200)
        .unwrap()
        .iter()
        .any(|workflow| workflow.id == parent.id));

    f.workflows
        .recover_claims(&f.bindings, RecoveryMode::Shared)
        .unwrap();
    assert_eq!(
        task_of(&f, &parent.id, "x").status,
        WorkflowTaskStatus::Running
    );
}

/// Item 8: a malformed or far-future token neither releases at once nor
/// strands the claim; its clock restarts and it is released one stale age later.
#[test]
fn untrusted_claim_times_are_rearmed_not_released_or_stranded() {
    for token in ["garbage", "2099-01-01T00:00:00+00:00"] {
        let f = fixture();
        let parent = binding(&f, None, None);
        create(
            &f,
            &parent.id,
            json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
        );
        f.workflows
            .advance(&parent.id, &f.bindings)
            .unwrap()
            .unwrap();
        set_claimed_at(&f, None, token);

        let first = f
            .workflows
            .recover_claims(&f.bindings, RecoveryMode::Shared);
        assert!(first.unwrap().settled.is_empty());
        assert_eq!(
            task_of(&f, &parent.id, "x").status,
            WorkflowTaskStatus::Claimed,
            "{token}: released while a launch may be in flight"
        );
        let stale = Utc::now() + chrono::Duration::minutes(11);
        assert_eq!(
            f.workflows
                .recover_claims_at(&f.bindings, stale, RecoveryMode::Shared)
                .unwrap()
                .settled,
            [parent.id.as_str()],
            "{token}: stranded"
        );
        assert_eq!(
            task_of(&f, &parent.id, "x").status,
            WorkflowTaskStatus::Pending
        );
    }
}

/// Item 3: settles are a CAS on the claim generation. A dispatcher whose claim
/// was taken over can neither renew nor settle it, and does not wake the driver.
#[test]
fn settles_compare_the_claim_generation() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    let first = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    let mut old_job = first.jobs[0].clone();
    // Another driver released the stale claim and claimed the task again.
    set_claimed_at(&f, None, &minutes_ago(11));
    f.workflows
        .recover_claims(&f.bindings, RecoveryMode::Shared)
        .unwrap();
    let second = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert_eq!(second.jobs.len(), 1);

    let woken_before = f.woken.lock().unwrap().len();
    assert!(!f.workflows.renew_claim(&mut old_job).unwrap());
    assert!(!f.workflows.dispatch_failed(&old_job, "late").unwrap());
    assert!(!f
        .workflows
        .dispatch_succeeded(&old_job, "late-child")
        .unwrap());
    assert_eq!(
        task_of(&f, &parent.id, "x").status,
        WorkflowTaskStatus::Claimed
    );
    assert_eq!(
        f.woken.lock().unwrap().len(),
        woken_before,
        "a lost settle must not wake the driver"
    );
    let mut job = second.jobs[0].clone();
    assert!(f.workflows.renew_claim(&mut job).unwrap());
    assert_eq!(job.claim_generation, second.jobs[0].claim_generation + 1);
    assert!(f.workflows.dispatch_succeeded(&job, "child").unwrap());
    assert_eq!(f.woken.lock().unwrap().len(), woken_before + 1);
    let task = task_of(&f, &parent.id, "x");
    assert_eq!(task.status, WorkflowTaskStatus::Running);
    assert_eq!(task.binding_id.as_deref(), Some("child"));
}

/// Round 2 item 5: the desktop's exclusive startup releases a claim without a
/// receipt at once, however fresh; shared passes leave it.
#[test]
fn exclusive_startup_releases_fresh_receiptless_claims_at_once() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    f.workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    let shared = f
        .workflows
        .recover_claims(&f.bindings, RecoveryMode::Shared);
    assert!(shared.unwrap().settled.is_empty());
    assert_eq!(
        task_of(&f, &parent.id, "x").status,
        WorkflowTaskStatus::Claimed
    );
    set_claimed_at(&f, None, "2999-01-01T00:00:00+00:00");
    let startup = f
        .workflows
        .recover_claims(&f.bindings, RecoveryMode::ExclusiveStartup)
        .unwrap();
    assert_eq!(startup.settled, [parent.id.as_str()]);
    assert_eq!(
        task_of(&f, &parent.id, "x").status,
        WorkflowTaskStatus::Pending
    );
}

/// Round 2 item 2: an error in one workflow's recovery keeps what was already
/// settled, recovers the other workflows, and reports the failing one. Fixed
/// ids put the broken workflow in the middle of the scan order.
#[test]
fn a_recovery_error_holds_back_only_its_workflow() {
    let f = fixture();
    let repo = WorkflowRepository::new(f.db.clone());
    for (id, keys) in [
        ("wf-a", &["a-ok"][..]),
        ("wf-b", &["b-broken", "b-later"]),
        ("wf-c", &["c-ok"]),
    ] {
        let tasks: Vec<Value> = keys
            .iter()
            .map(|key| json!({"key": key, "prompt": "p"}))
            .collect();
        let fresh = f
            .workflows
            .create(
                serde_json::from_value(json!({"workflowId": id, "stages": [
                    {"key": "s", "tasks": tasks}
                ]}))
                .unwrap(),
            )
            .unwrap();
        let mut running = fresh.clone();
        running.stages[0].status = WorkflowStageStatus::Running;
        assert!(repo.save_progress(&fresh, &running).unwrap());
        for key in keys {
            let generation = repo.claim_task(id, 0, key).unwrap().unwrap();
            let receipt = binding(&f, None, None);
            with_session(&f, &receipt.id);
            assert!(repo
                .bind_receipt(id, 0, key, generation, &receipt.id)
                .unwrap());
        }
    }
    let order: Vec<String> = repo
        .claimed_tasks()
        .unwrap()
        .into_iter()
        .map(|claim| claim.task_key)
        .collect();
    assert_eq!(order, ["a-ok", "b-broken", "b-later", "c-ok"]);
    f.db.connection()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER broken BEFORE UPDATE ON workflow_tasks
             WHEN OLD.task_key = 'b-broken'
             BEGIN SELECT RAISE(ABORT, 'injected'); END;",
        )
        .unwrap();

    let report = f
        .workflows
        .recover_claims(&f.bindings, RecoveryMode::Shared)
        .unwrap();
    assert_eq!(report.settled, ["wf-a", "wf-c"]);
    assert_eq!(report.incomplete, ["wf-b"]);
    // The workflow's recovery stops at its first error; later claims wait too.
    for key in ["b-broken", "b-later"] {
        assert_eq!(task_of(&f, "wf-b", key).status, WorkflowTaskStatus::Claimed);
    }
    assert_eq!(
        task_of(&f, "wf-a", "a-ok").status,
        WorkflowTaskStatus::Running
    );
    assert_eq!(
        task_of(&f, "wf-c", "c-ok").status,
        WorkflowTaskStatus::Running
    );

    f.db.connection()
        .unwrap()
        .execute_batch("DROP TRIGGER broken;")
        .unwrap();
    let retry = f
        .workflows
        .recover_claims(&f.bindings, RecoveryMode::Shared)
        .unwrap();
    assert_eq!(retry.settled, ["wf-b"]);
    assert!(retry.incomplete.is_empty());
    assert_eq!(
        task_of(&f, "wf-b", "b-later").status,
        WorkflowTaskStatus::Running
    );
}

/// Round 3 item 2 (legacy path, no recorded receipt): the metadata lookup needs
/// provenance (a child of the workflow, or its own dispatch envelope names it),
/// integer stage indexes and a matching claim generation. Copied metadata on an
/// unrelated binding never wins, however new or live.
#[test]
fn legacy_receipt_lookup_requires_provenance() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    let job = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap()
        .jobs
        .remove(0);
    let live = |parent_id: Option<&str>, metadata: Value| {
        let child = binding(&f, parent_id, Some(metadata));
        with_session(&f, &child.id);
        child
    };
    let pointer = job.receipt_metadata()["workflowTask"].clone();
    // The real receipt: under the workflow, no session yet.
    let receipt = binding(&f, Some(&parent.id), Some(job.receipt_metadata()));
    // Newer, live, but not provably this launch.
    let other_parent = binding(&f, None, None);
    live(Some(&other_parent.id), job.receipt_metadata());
    live(None, job.receipt_metadata());
    let mut boolean_stage = pointer.clone();
    boolean_stage["stageIndex"] = json!(false);
    live(Some(&parent.id), json!({"workflowTask": boolean_stage}));
    let mut string_stage = pointer.clone();
    string_stage["stageIndex"] = json!("0");
    live(Some(&parent.id), json!({"workflowTask": string_stage}));
    let mut old_generation = pointer.clone();
    old_generation["claimGeneration"] = json!(job.claim_generation - 1);
    live(Some(&parent.id), json!({"workflowTask": old_generation}));
    binding(&f, Some(&parent.id), Some(json!("not an object")));
    f.db.connection()
        .unwrap()
        .execute(
            "UPDATE task_bindings SET metadata = '{broken' WHERE metadata = '\"not an object\"'",
            [],
        )
        .unwrap();

    let report = f
        .workflows
        .recover_claims(&f.bindings, RecoveryMode::Shared)
        .unwrap();
    assert_eq!(report.settled, [parent.id.as_str()]);
    let task = task_of(&f, &parent.id, "x");
    assert_eq!(task.status, WorkflowTaskStatus::Failed, "{task:?}");
    assert_eq!(task.binding_id.as_deref(), Some(receipt.id.as_str()));
}

/// Round 3 item 2: a binding outside the workflow counts when its own dispatch
/// envelope names it.
#[test]
fn legacy_receipt_lookup_accepts_its_own_envelope() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    let job = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap()
        .jobs
        .remove(0);
    let receipt = binding(&f, None, Some(job.receipt_metadata()));
    let mut metadata = job.receipt_metadata();
    metadata["dispatchEnvelope"] = json!({ "bindingId": receipt.id });
    f.bindings
        .update(
            &receipt.id,
            UpdateTaskBindingRequest {
                session_id: Some("pty-live".into()),
                metadata: Some(metadata),
                ..Default::default()
            },
        )
        .unwrap();

    f.workflows
        .recover_claims(&f.bindings, RecoveryMode::Shared)
        .unwrap();
    let task = task_of(&f, &parent.id, "x");
    assert_eq!(task.status, WorkflowTaskStatus::Running);
    assert_eq!(task.binding_id.as_deref(), Some(receipt.id.as_str()));
}

/// Round 4 item 2: a sibling under the same workflow that copied the receipt
/// metadata, but whose own envelope names another binding, is not a candidate.
#[test]
fn a_sibling_whose_envelope_names_another_binding_is_not_a_receipt() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    let job = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap()
        .jobs
        .remove(0);
    let receipt = binding(&f, Some(&parent.id), Some(job.receipt_metadata()));
    let mut own = job.receipt_metadata();
    own["dispatchEnvelope"] = json!({ "bindingId": receipt.id });
    f.bindings
        .update(
            &receipt.id,
            UpdateTaskBindingRequest {
                metadata: Some(own),
                ..Default::default()
            },
        )
        .unwrap();
    let sibling = binding(&f, Some(&parent.id), None);
    let mut copied = job.receipt_metadata();
    copied["dispatchEnvelope"] = json!({ "bindingId": receipt.id });
    f.bindings
        .update(
            &sibling.id,
            UpdateTaskBindingRequest {
                session_id: Some("pty-sibling".into()),
                metadata: Some(copied),
                ..Default::default()
            },
        )
        .unwrap();

    let report = f
        .workflows
        .recover_claims(&f.bindings, RecoveryMode::Shared)
        .unwrap();
    assert_eq!(report.settled, [parent.id.as_str()]);
    let task = task_of(&f, &parent.id, "x");
    assert_eq!(task.status, WorkflowTaskStatus::Failed, "{task:?}");
    assert_eq!(task.binding_id.as_deref(), Some(receipt.id.as_str()));
}

/// Round 4 item 2: two equally plausible receipts are ambiguous. Recovery neither
/// adopts nor releases, even on exclusive startup; the workflow stays held.
#[test]
fn ambiguous_legacy_receipts_hold_the_workflow() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    let job = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap()
        .jobs
        .remove(0);
    let first = binding(&f, Some(&parent.id), Some(job.receipt_metadata()));
    with_session(&f, &first.id);
    binding(&f, Some(&parent.id), Some(job.receipt_metadata()));

    for mode in [RecoveryMode::ExclusiveStartup, RecoveryMode::Shared] {
        let report = f.workflows.recover_claims(&f.bindings, mode).unwrap();
        assert!(report.settled.is_empty(), "{report:?}");
        assert_eq!(report.incomplete, [parent.id.as_str()]);
        let task = task_of(&f, &parent.id, "x");
        assert_eq!(task.status, WorkflowTaskStatus::Claimed);
        assert!(task.binding_id.is_none());
    }
    let stale = Utc::now() + chrono::Duration::minutes(11);
    let report = f
        .workflows
        .recover_claims_at(&f.bindings, stale, RecoveryMode::Shared)
        .unwrap();
    assert_eq!(report.incomplete, [parent.id.as_str()]);
    assert_eq!(
        task_of(&f, &parent.id, "x").status,
        WorkflowTaskStatus::Claimed
    );
}

/// Round 4 item 1 (Codex repro): a V50 claim whose live child is found through
/// metadata, settling fails, then an update replaces the metadata. The receipt
/// was pinned before settling, so a later stale pass adopts it instead of
/// releasing the claim for a second launch.
#[test]
fn a_legacy_receipt_is_pinned_before_settling() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    let job = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap()
        .jobs
        .remove(0);
    // V50 pointer: no claim generation.
    let legacy = json!({"workflowTask": {
        "workflowId": job.workflow_id, "stageIndex": job.stage_index, "taskKey": job.task_key
    }});
    let child = binding(&f, Some(&parent.id), Some(legacy));
    with_session(&f, &child.id);
    f.db.connection()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_settle BEFORE UPDATE ON workflow_tasks
             WHEN OLD.task_key = 'x' AND NEW.status <> 'claimed'
             BEGIN SELECT RAISE(ABORT, 'injected'); END;",
        )
        .unwrap();
    let report = f
        .workflows
        .recover_claims(&f.bindings, RecoveryMode::Shared)
        .unwrap();
    assert_eq!(report.incomplete, [parent.id.as_str()]);
    f.bindings
        .update(
            &child.id,
            UpdateTaskBindingRequest {
                metadata: Some(json!({"replaced": true})),
                ..Default::default()
            },
        )
        .unwrap();
    f.db.connection()
        .unwrap()
        .execute_batch("DROP TRIGGER no_settle;")
        .unwrap();

    let stale = Utc::now() + chrono::Duration::minutes(11);
    let report = f
        .workflows
        .recover_claims_at(&f.bindings, stale, RecoveryMode::Shared)
        .unwrap();
    assert_eq!(report.settled, [parent.id.as_str()]);
    let task = task_of(&f, &parent.id, "x");
    assert_eq!(
        task.status,
        WorkflowTaskStatus::Running,
        "released: {task:?}"
    );
    assert_eq!(task.binding_id.as_deref(), Some(child.id.as_str()));
}

/// Round 3 item 1 (Codex repro): the launch was recorded, settling it failed
/// twice, and a later update replaced the binding's metadata. The recorded
/// receipt still decides: adopted on a restart, never released.
#[test]
fn a_recorded_receipt_survives_metadata_replacement() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([
            {"key": "s", "tasks": [{"key": "x", "prompt": "x"}, {"key": "y", "prompt": "y"}]}
        ]),
    );
    let jobs = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap()
        .jobs;
    let mut receipts = Vec::new();
    for job in &jobs {
        let child = binding(&f, Some(&parent.id), Some(job.receipt_metadata()));
        assert_eq!(
            f.workflows
                .bind_receipt(&job.receipt_metadata(), &child.id, None)
                .unwrap(),
            Some(true)
        );
        receipts.push(child);
    }
    // x launched; y's binding was then deleted. Both lost their metadata.
    with_session(&f, &receipts[0].id);
    f.bindings
        .update(
            &receipts[0].id,
            UpdateTaskBindingRequest {
                metadata: Some(json!({"unrelated": true})),
                ..Default::default()
            },
        )
        .unwrap();
    f.bindings.delete(&receipts[1].id).unwrap();
    assert_eq!(
        f.workflows
            .bind_receipt(&json!({"other": 1}), &receipts[0].id, None)
            .unwrap(),
        None
    );

    let report = f
        .workflows
        .recover_claims(&f.bindings, RecoveryMode::ExclusiveStartup)
        .unwrap();
    assert_eq!(report.settled, [parent.id.as_str()]);
    let x = task_of(&f, &parent.id, "x");
    assert_eq!(x.status, WorkflowTaskStatus::Running);
    assert_eq!(x.binding_id.as_deref(), Some(receipts[0].id.as_str()));
    let y = task_of(&f, &parent.id, "y");
    assert_eq!(
        y.status,
        WorkflowTaskStatus::Failed,
        "a deleted receipt is never released"
    );
    assert_eq!(y.binding_id.as_deref(), Some(receipts[1].id.as_str()));
}

/// Round 3 item 1: a dispatcher whose claim is gone learns it before launching.
#[test]
fn bind_receipt_refuses_a_lost_claim() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    let mut job = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap()
        .jobs
        .remove(0);
    let stale = job.receipt_metadata();
    assert!(f.workflows.renew_claim(&mut job).unwrap());
    let child = binding(&f, Some(&parent.id), Some(stale.clone()));
    assert_eq!(
        f.workflows.bind_receipt(&stale, &child.id, None).unwrap(),
        Some(false)
    );
    let mut malformed = stale.clone();
    malformed["workflowTask"]["stageIndex"] = json!("0");
    assert!(f
        .workflows
        .bind_receipt(&malformed, &child.id, None)
        .is_err());
}

/// Round 3 item 5: if a later claim of the batch errors, the earlier ones go
/// back to pending instead of being stranded without a job.
#[test]
fn a_failed_batch_claim_unwinds_the_claims_already_taken() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([
            {"key": "s", "tasks": [{"key": "a", "prompt": "a"}, {"key": "b", "prompt": "b"}]}
        ]),
    );
    f.db.connection()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_b BEFORE UPDATE ON workflow_tasks
             WHEN OLD.task_key = 'b' AND NEW.status = 'claimed'
             BEGIN SELECT RAISE(ABORT, 'injected'); END;",
        )
        .unwrap();
    assert!(f.workflows.advance(&parent.id, &f.bindings).is_err());
    assert_eq!(
        task_of(&f, &parent.id, "a").status,
        WorkflowTaskStatus::Pending
    );
    assert_eq!(
        task_of(&f, &parent.id, "b").status,
        WorkflowTaskStatus::Pending
    );

    f.db.connection()
        .unwrap()
        .execute_batch("DROP TRIGGER no_b;")
        .unwrap();
    let outcome = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert_eq!(outcome.jobs.len(), 2);
}

/// Round 2 item 1: a pass reducing a stale snapshot persists and claims
/// nothing; `advance` reloads and reduces the current state instead.
#[test]
fn a_stale_reduction_is_discarded_and_reduced_again() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    let stale = f.workflows.get(&parent.id).unwrap().unwrap();
    let first = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    let child = run_job(&f, &first.jobs[0], true);

    assert!(f
        .workflows
        .advance_snapshot(stale, &f.bindings)
        .unwrap()
        .is_none());
    let task = task_of(&f, &parent.id, "x");
    assert_eq!(task.status, WorkflowTaskStatus::Running);
    assert_eq!(task.binding_id.as_deref(), Some(child.id.as_str()));

    complete(&f, &child.id, None);
    let next = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert!(next.jobs.is_empty());
    assert_eq!(next.workflow.status, WorkflowStatus::Done);
}

/// Round 2 item 1: when another writer advances the workflow between this pass's
/// read and its save, `advance` reloads and reduces again instead of failing or
/// writing its stale reduction.
#[test]
fn advance_retries_after_a_concurrent_write() {
    let f = Arc::new(fixture());
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    let other = f.clone();
    let id = parent.id.clone();
    let child_id = Arc::new(Mutex::new(None));
    let seen = child_id.clone();
    *f.workflows.before_save.lock() = Some(Box::new(move || {
        let outcome = other
            .workflows
            .advance(&id, &other.bindings)
            .unwrap()
            .unwrap();
        let child = run_job(&other, &outcome.jobs[0], true);
        *seen.lock().unwrap() = Some(child.id);
    }));

    let outcome = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap();
    assert!(
        outcome.jobs.is_empty(),
        "the concurrent writer already launched x"
    );
    let child = child_id.lock().unwrap().clone().expect("hook ran");
    let task = task_of(&f, &parent.id, "x");
    assert_eq!(task.status, WorkflowTaskStatus::Running);
    assert_eq!(task.binding_id.as_deref(), Some(child.as_str()));
    assert_eq!(
        outcome.workflow.stages[0].tasks[0].status,
        WorkflowTaskStatus::Running
    );
}

/// Round 4 item 1: if the legacy receipt cannot be pinned (the claim changed
/// underneath), nothing is settled and the workflow is held for the next pass.
#[test]
fn a_legacy_receipt_that_cannot_be_pinned_settles_nothing() {
    let f = fixture();
    let parent = binding(&f, None, None);
    create(
        &f,
        &parent.id,
        json!([{"key": "s", "tasks": [{"key": "x", "prompt": "x"}]}]),
    );
    let job = f
        .workflows
        .advance(&parent.id, &f.bindings)
        .unwrap()
        .unwrap()
        .jobs
        .remove(0);
    let child = binding(&f, Some(&parent.id), Some(job.receipt_metadata()));
    with_session(&f, &child.id);
    // The pin's UPDATE silently changes no row, as if the claim moved on.
    f.db.connection()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_pin BEFORE UPDATE ON workflow_tasks
             WHEN NEW.receipt_binding_id IS NOT OLD.receipt_binding_id
             BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
    let report = f
        .workflows
        .recover_claims(&f.bindings, RecoveryMode::Shared)
        .unwrap();
    assert!(report.settled.is_empty(), "{report:?}");
    assert_eq!(report.incomplete, [parent.id.as_str()]);
    assert_eq!(
        task_of(&f, &parent.id, "x").status,
        WorkflowTaskStatus::Claimed
    );
}

#[path = "workflow_fencing_tests.rs"]
mod fencing;
