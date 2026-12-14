use super::{desktop_moves_past_window, follower, on_both, Side};
use crate::models::orchestration_lease::*;
use crate::models::workflow::*;
use crate::repository::{LeaseRepository, WorkflowRepository};
use crate::services::workflow_engine::initial_workflow;
use chrono::{DateTime, Utc};

fn sample() -> Workflow {
    let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
        "workflowId": "wf",
        "pools": {"codex": 2},
        "stages": [
            {"key": "plan", "tasks": [
                {"key": "a", "prompt": "p", "resultSchema": {"type": "object"}},
                {"key": "c", "prompt": "c"}
            ]},
            {"key": "impl", "requiresApproval": true,
             "tasks": [{"key": "z", "prompt": "z"}, {"key": "b", "prompt": "b", "cliTool": "codex"}]}
        ]
    }))
    .unwrap();
    initial_workflow(&request, "t0")
}

fn t0() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-14T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn fence(side: &Side) -> LeaseFence {
    let owner = LeaseOwner {
        id: "host".into(),
        kind: LeaseOwnerKind::Desktop,
        pid: 1,
        started_at: 1,
        protocol: ORCHESTRATOR_PROTOCOL,
    };
    match LeaseRepository::new(side.db.clone())
        .try_acquire(ORCHESTRATION_LEASE_NAME, &owner, &t0)
        .unwrap()
    {
        AcquireOutcome::Acquired(grant) => grant.fence,
        other => panic!("{}: expected Acquired, got {other:?}", side.label),
    }
}

fn task(repo: &WorkflowRepository, stage: usize, key: &str) -> WorkflowTask {
    repo.get("wf").unwrap().unwrap().stages[stage]
        .tasks
        .iter()
        .find(|t| t.key == key)
        .unwrap()
        .clone()
}

#[test]
fn workflow_repository_matrix() {
    on_both(|side| {
        let l = side.label;
        let repo = WorkflowRepository::new(side.db.clone());
        let fresh = sample();
        repo.insert(&fresh).unwrap();
        assert_eq!(repo.list(false, 10).unwrap().len(), 1, "{l}");
        assert_eq!(repo.list(true, 10).unwrap().len(), 1, "{l}");
        assert!(repo.get("missing").unwrap().is_none());

        let mut running = fresh.clone();
        running.stages[0].status = WorkflowStageStatus::Running;
        assert!(repo.save_progress(&fresh, &running).unwrap(), "{l}");
        let running = repo.get("wf").unwrap().unwrap();

        // Conflict: the workflow row and stage change would apply, the task row
        // does not hold its `before` state -> nothing is written on either side.
        let mut stale_before = running.clone();
        stale_before.stages[0].tasks[0].status = WorkflowTaskStatus::Running;
        let mut stale_after = stale_before.clone();
        stale_after.status = WorkflowStatus::Failed;
        stale_after.stages[0].error = Some("stale".into());
        stale_after.stages[0].tasks[0].status = WorkflowTaskStatus::Failed;
        assert!(
            !repo.save_progress(&stale_before, &stale_after).unwrap(),
            "{l}"
        );
        let now = repo.get("wf").unwrap().unwrap();
        assert_eq!(now.status, running.status, "{l}: partial save committed");
        assert!(now.stages[0].error.is_none(), "{l}: partial save committed");

        // Claim lifecycle, unfenced.
        let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
        assert!(repo.claim_task("wf", 0, "a").unwrap().is_none(), "{l}");
        assert!(repo
            .claim_is_outstanding_without_receipt("wf", 0, "a", generation)
            .unwrap());
        assert!(repo.rearm_claim("wf", 0, "a", generation).unwrap(), "{l}");
        let renewed = repo.refresh_claim("wf", 0, "a", generation).unwrap();
        assert!(renewed.is_some(), "{l}");
        let generation = renewed.unwrap();
        assert!(
            repo.bind_receipt("wf", 0, "a", generation, "b1").unwrap(),
            "{l}"
        );
        assert!(!repo
            .claim_is_outstanding_without_receipt("wf", 0, "a", generation)
            .unwrap());
        let claimed = repo.claimed_tasks().unwrap();
        assert_eq!(claimed.len(), 1, "{l}");
        assert_eq!(claimed[0].receipt_binding_id.as_deref(), Some("b1"));
        assert!(repo
            .settle_claim(
                "wf",
                0,
                "a",
                generation,
                WorkflowTaskStatus::Running,
                Some("b1"),
                None
            )
            .unwrap());
        assert_eq!(
            task(&repo, 0, "a").status,
            WorkflowTaskStatus::Running,
            "{l}"
        );

        // Fenced variants against a real lease row.
        let fence = fence(side);
        let forged = LeaseFence {
            epoch: fence.epoch + 7,
            owner_id: "other".into(),
        };
        assert!(repo
            .claim_task_fenced("wf", 0, "c", Some(&forged))
            .unwrap()
            .is_none());
        let g = repo
            .claim_task_fenced("wf", 0, "c", Some(&fence))
            .unwrap()
            .unwrap();
        let g = repo
            .refresh_claim_fenced("wf", 0, "c", g, Some(&fence))
            .unwrap()
            .unwrap();
        assert!(repo
            .bind_receipt_fenced("wf", 0, "c", g, "b2", Some(fence.epoch), Some(&fence))
            .unwrap());
        assert!(!repo
            .settle_recovered_claim_fenced(
                "wf",
                0,
                "c",
                g,
                WorkflowTaskStatus::Failed,
                None,
                Some("x"),
                Some("wrong"),
                Some(&fence)
            )
            .unwrap());
        assert!(
            repo.settle_recovered_claim_fenced(
                "wf",
                0,
                "c",
                g,
                WorkflowTaskStatus::Failed,
                None,
                Some("x"),
                Some("b2"),
                Some(&fence)
            )
            .unwrap(),
            "{l}"
        );
        assert_eq!(
            task(&repo, 0, "c").status,
            WorkflowTaskStatus::Failed,
            "{l}"
        );

        // release_receiptless_on inside a caller's write transaction.
        let mut stage1 = repo.get("wf").unwrap().unwrap();
        let before = stage1.clone();
        stage1.stages[1].status = WorkflowStageStatus::Running;
        assert!(repo.save_progress(&before, &stage1).unwrap());
        let gz = repo.claim_task("wf", 1, "z").unwrap().unwrap();
        let released = side
            .db
            .write_tx(rusqlite::TransactionBehavior::Immediate, |tx| {
                WorkflowRepository::release_receiptless_on(tx, "wf", 1, "z", gz, &fence)
            })
            .unwrap();
        assert!(released, "{l}");
        assert_eq!(
            task(&repo, 1, "z").status,
            WorkflowTaskStatus::Pending,
            "{l}"
        );
        assert!(repo
            .settle_claim_fenced(
                "wf",
                1,
                "z",
                gz,
                WorkflowTaskStatus::Done,
                None,
                None,
                Some(&fence)
            )
            .is_ok());

        // Approval: only a stage waiting for approval accepts it.
        assert!(!repo.approve("wf", 1, "t1", "test").unwrap(), "{l}");
        let mut waiting = repo.get("wf").unwrap().unwrap();
        let before = waiting.clone();
        waiting.stages[1].status = WorkflowStageStatus::WaitingApproval;
        assert!(repo.save_progress(&before, &waiting).unwrap());
        assert!(repo.approve("wf", 1, "t1", "test").unwrap(), "{l}");
        assert!(!repo.approve("wf", 1, "t2", "test").unwrap(), "{l}");

        let on_disk = WorkflowRepository::new(side.desktop.clone());
        let stored = on_disk.get("wf").unwrap().unwrap();
        assert_eq!(stored.stages[1].approved_at.as_deref(), Some("t1"), "{l}");
        assert_eq!(
            stored.stages[0].tasks[1].status,
            WorkflowTaskStatus::Failed,
            "{l}"
        );
    });
}

#[test]
fn follower_workflow_write_outside_the_window_writes_nothing() {
    let side = follower();
    desktop_moves_past_window(&side);
    let repo = WorkflowRepository::new(side.db.clone());
    let error = repo.insert(&sample()).unwrap_err();
    assert!(error.contains("DB_SCHEMA_OUT_OF_WINDOW"), "{error}");
    assert!(WorkflowRepository::new(side.desktop.clone())
        .get("wf")
        .unwrap()
        .is_none());
}
