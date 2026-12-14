use super::{desktop_moves_past_window, follower, on_both};
use crate::models::task_binding::*;
use crate::models::task_verification::{TaskCompletionAcceptance, TaskCompletionCriteria};
use crate::repository::{RowExpectation, TaskBindingRepository};
use crate::utils::error::AppError;

fn binding(id: &str, role: TaskBindingRole) -> TaskBinding {
    TaskBinding {
        id: id.to_string(),
        title: format!("binding-{id}"),
        role,
        parent_id: None,
        plan_path: Some("D:/repo/.claude/plans/plan.md".into()),
        normalized_plan_path: Some("d:/repo/.claude/plans/plan.md".into()),
        prompt: Some("prompt".into()),
        session_id: Some(format!("pty-{id}")),
        resume_id: Some(format!("resume-{id}")),
        pane_id: Some(format!("pane-{id}")),
        tab_id: Some(format!("tab-{id}")),
        todo_id: None,
        project_path: "D:/repo".into(),
        workspace_name: Some("workspace".into()),
        cli_tool: "claude".into(),
        status: TaskBindingStatus::Pending,
        report_revision: 0,
        progress: 0,
        completion_summary: None,
        exit_code: None,
        sort_order: 0,
        worker_kind: None,
        metadata: Some(serde_json::json!({ "planHash": "hash" })),
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
    }
}

#[test]
fn task_binding_repository_matrix() {
    on_both(|side| {
        let l = side.label;
        let repo = TaskBindingRepository::new(side.db.clone());
        repo.insert(&binding("leader", TaskBindingRole::Leader))
            .unwrap();
        let mut worker = binding("worker", TaskBindingRole::Worker);
        worker.parent_id = Some("leader".into());
        worker.metadata = Some(serde_json::json!({
            "wf": {"workflowId": "leader", "stageIndex": 0, "taskKey": "a", "claimGeneration": 3}
        }));
        repo.insert(&worker).unwrap();
        let mut grandchild = binding("grandchild", TaskBindingRole::Worker);
        grandchild.parent_id = Some("worker".into());
        repo.insert(&grandchild).unwrap();

        assert_eq!(
            repo.get("leader").unwrap().unwrap().role,
            TaskBindingRole::Leader,
            "{l}"
        );
        assert!(repo.get("missing").unwrap().is_none());
        assert_eq!(
            repo.find_by_session_id("pty-worker").unwrap().unwrap().id,
            "worker",
            "{l}"
        );
        assert_eq!(
            repo.find_leader_by_plan("d:/repo/.claude/plans/plan.md", Some("D:/repo"))
                .unwrap()
                .unwrap()
                .id,
            "leader"
        );
        assert_eq!(repo.find_workers_of("leader").unwrap().len(), 1, "{l}");
        assert_eq!(
            repo.find_worker_for_registration("leader", "pty-worker", Some("resume-worker"))
                .unwrap()
                .map(|b| b.id)
                .as_deref(),
            Some("worker"),
            "{l}"
        );
        let receipts = repo
            .find_workflow_receipts("wf", "leader", 0, "a", 3)
            .unwrap();
        assert_eq!(receipts.len(), 1, "{l}");
        assert!(repo
            .find_workflow_receipts("wf", "leader", 0, "a", 4)
            .unwrap()
            .is_empty());

        let running = UpdateTaskBindingRequest {
            status: Some(TaskBindingStatus::Running),
            ..Default::default()
        };
        assert!(repo.update("worker", &running).unwrap(), "{l}");
        assert!(repo
            .update_with_result_reset("worker", &running, true)
            .unwrap());

        // Paged query in one read snapshot.
        let page = repo
            .query(&TaskBindingQuery {
                role: Some(TaskBindingRole::Worker),
                limit: Some(1),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(page.total, 2, "{l}");
        assert!(page.has_more, "{l}");
        assert!(page.revision.is_some());
        let again = repo
            .query(&TaskBindingQuery {
                role: Some(TaskBindingRole::Worker),
                limit: Some(1),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(page.revision, again.revision, "{l}: no write in between");

        // BindingTx: a stale expectation changes nothing, an Err rolls back.
        let stale = RowExpectation {
            session_id: Some("other"),
            report_revision: 0,
            status: None,
        };
        let waiting = UpdateTaskBindingRequest {
            status: Some(TaskBindingStatus::Waiting),
            ..Default::default()
        };
        assert!(!repo
            .write_tx(|tx| tx.update_if_unchanged("worker", &stale, &waiting))
            .unwrap());
        let rolled_back = repo.write_tx(|tx| {
            tx.update_with_result_reset("leader", &waiting, false)?;
            Err::<(), _>(AppError::from("boom"))
        });
        assert!(rolled_back.is_err());
        assert_eq!(
            repo.get("leader").unwrap().unwrap().status,
            TaskBindingStatus::Pending,
            "{l}: rolled-back write is visible"
        );
        repo.write_tx(|tx| {
            assert!(tx.get("leader")?.is_some());
            assert!(tx.find_by_session_id("pty-leader")?.is_some());
            assert!(tx
                .find_leader_by_plan("d:/repo/.claude/plans/plan.md", Some("D:/repo"))?
                .is_some());
            assert_eq!(tx.find_workers_of("leader")?.len(), 1);
            assert!(tx
                .find_worker_for_registration("leader", "pty-worker", None)?
                .is_some());
            tx.insert(&binding("extra", TaskBindingRole::Worker))?;
            assert!(tx.delete("extra")?);
            Ok(())
        })
        .unwrap();

        // Completion policy and acceptance.
        assert_eq!(repo.completion_record("worker").unwrap().revision, 0, "{l}");
        let criteria = TaskCompletionCriteria {
            definition_of_done: "done".into(),
            required_commands: vec!["cargo test".into()],
        };
        repo.set_completion_criteria("worker", 0, &criteria)
            .unwrap();
        let conflict = repo
            .set_completion_criteria("worker", 0, &criteria)
            .unwrap_err();
        assert_eq!(conflict.code(), Some("COMPLETION_CONFLICT"), "{l}");
        let record = repo.completion_record("worker").unwrap();
        assert_eq!(record.revision, 1, "{l}");
        let completed = UpdateTaskBindingRequest {
            status: Some(TaskBindingStatus::Completed),
            ..Default::default()
        };
        repo.update("worker", &completed).unwrap();
        let report_revision = repo.get("worker").unwrap().unwrap().report_revision;
        let acceptance = TaskCompletionAcceptance {
            accepted_at: "t".into(),
            note: "ok".into(),
            criteria_revision: 1,
            report_revision,
            fingerprint: None,
            evidence_ids: vec![],
        };
        repo.accept_completion("worker", &acceptance).unwrap();
        assert!(repo
            .completion_record("worker")
            .unwrap()
            .acceptance
            .is_some());

        assert!(repo.delete("leader").unwrap(), "{l}");
        let mut removed = repo.delete_cascade("worker").unwrap();
        removed.sort();
        assert_eq!(removed, ["grandchild", "worker"], "{l}");

        let on_disk = TaskBindingRepository::new(side.desktop.clone());
        assert!(on_disk.get("worker").unwrap().is_none(), "{l}");
        assert!(on_disk.get("leader").unwrap().is_none(), "{l}");
    });
}

#[test]
fn follower_task_binding_write_outside_the_window_writes_nothing() {
    let side = follower();
    desktop_moves_past_window(&side);
    let repo = TaskBindingRepository::new(side.db.clone());
    let error = repo
        .insert(&binding("leader", TaskBindingRole::Leader))
        .unwrap_err();
    assert!(error.contains("DB_SCHEMA_OUT_OF_WINDOW"), "{error}");
    let error = repo.write_tx(|tx| tx.delete("leader")).unwrap_err();
    assert!(
        error.to_string().contains("DB_FOLLOWER_READ_ONLY"),
        "{error}"
    );
    assert!(TaskBindingRepository::new(side.desktop.clone())
        .get("leader")
        .unwrap()
        .is_none());
}
