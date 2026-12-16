use super::*;
use crate::repository::{Database, TaskBindingRepository};

fn service() -> TaskBindingService {
    let db = Arc::new(Database::new_in_memory().expect("should create db"));
    TaskBindingService::new(Arc::new(TaskBindingRepository::new(db)))
}

fn session_binding(
    service: &TaskBindingService,
    session_id: &str,
    status: TaskBindingStatus,
    completion_summary: Option<&str>,
    exit_code: Option<i32>,
) -> TaskBinding {
    let created = service
        .create(CreateTaskBindingRequest {
            title: "Session task".into(),
            role: Some(TaskBindingRole::Task),
            parent_id: None,
            plan_path: None,
            normalized_plan_path: None,
            prompt: Some("implement".into()),
            session_id: Some(session_id.into()),
            resume_id: None,
            pane_id: None,
            tab_id: None,
            todo_id: None,
            project_path: "D:/repo".into(),
            workspace_name: None,
            cli_tool: Some("codex".into()),
            worker_kind: None,
            metadata: None,
        })
        .expect("create binding");
    service
        .update(
            &created.id,
            UpdateTaskBindingRequest {
                status: Some(status),
                completion_summary: completion_summary.map(str::to_string),
                exit_code,
                ..Default::default()
            },
        )
        .expect("set binding state")
}

#[test]
fn record_terminal_exit_fails_an_unreported_task_without_changing_progress() {
    let service = service();
    let binding = session_binding(
        &service,
        "session-running",
        TaskBindingStatus::Running,
        None,
        None,
    );

    let updated = service
        .record_terminal_exit("session-running", 23)
        .expect("record exit")
        .expect("binding should exist");

    assert_eq!(updated.id, binding.id);
    assert_eq!(updated.status, TaskBindingStatus::Failed);
    assert_eq!(updated.exit_code, Some(23));
    assert_eq!(updated.progress, 0);
    assert_eq!(updated.completion_summary, None);
}

#[test]
fn unreported_exit_observer_fires_only_for_in_progress_children() {
    let service = service();
    let seen = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
    let sink = seen.clone();
    service.set_unreported_exit_observer(
        "test",
        Arc::new(move |binding: &TaskBinding| {
            sink.lock().push(binding.id.clone());
        }),
    );
    let parent = session_binding(&service, "leader", TaskBindingStatus::Running, None, None);
    let child = |sid: &str, status, summary: Option<&str>| {
        let binding = session_binding(&service, sid, status, summary, None);
        service
            .update(
                &binding.id,
                UpdateTaskBindingRequest {
                    parent_id: Some(parent.id.clone()),
                    ..Default::default()
                },
            )
            .expect("set parent")
    };
    let running = child("w-running", TaskBindingStatus::Running, None);
    let reported = child("w-failed", TaskBindingStatus::Failed, Some("boom"));
    let done = child("w-done", TaskBindingStatus::Completed, Some("ok"));

    for sid in ["w-running", "w-failed", "w-done", "leader"] {
        service.record_terminal_exit(sid, 1).expect("record exit");
    }
    // Second exit event for the same worker must not notify again.
    service
        .record_terminal_exit("w-running", -1)
        .expect("record exit");

    assert_eq!(*seen.lock(), vec![running.id]);
    let _ = (reported, done);
}

#[test]
fn record_terminal_exit_preserves_a_reported_completion() {
    let service = service();
    let binding = session_binding(
        &service,
        "session-completed",
        TaskBindingStatus::Completed,
        Some("implementation and tests complete"),
        None,
    );

    let updated = service
        .record_terminal_exit("session-completed", 0)
        .expect("record exit")
        .expect("binding should exist");

    assert_eq!(updated.id, binding.id);
    assert_eq!(updated.status, TaskBindingStatus::Completed);
    assert_eq!(
        updated.completion_summary.as_deref(),
        Some("implementation and tests complete")
    );
    assert_eq!(updated.exit_code, Some(0));
}

#[test]
fn record_terminal_exit_rejects_an_unreported_completed_state() {
    let service = service();
    session_binding(
        &service,
        "session-empty-completion",
        TaskBindingStatus::Completed,
        Some("   "),
        None,
    );

    let updated = service
        .record_terminal_exit("session-empty-completion", 0)
        .expect("record exit")
        .expect("binding should exist");

    assert_eq!(updated.status, TaskBindingStatus::Failed);
    assert_eq!(updated.exit_code, Some(0));
}

#[test]
fn record_terminal_exit_ignores_unknown_or_blank_sessions() {
    let service = service();

    assert!(service
        .record_terminal_exit("missing-session", -1)
        .expect("unknown session is valid")
        .is_none());
    assert!(service
        .record_terminal_exit("   ", -1)
        .expect("blank session is valid")
        .is_none());
}

#[test]
fn record_terminal_exit_does_not_replace_known_code_with_unknown_sentinel() {
    {
        let service = service();
        session_binding(
            &service,
            "session-exit-order",
            TaskBindingStatus::Running,
            None,
            None,
        );

        let first = service
            .record_terminal_exit("session-exit-order", 7)
            .expect("record real exit")
            .expect("binding should exist");
        assert_eq!(first.exit_code, Some(7));

        let second = service
            .record_terminal_exit("session-exit-order", -1)
            .expect("record late kill")
            .expect("binding should exist");
        assert_eq!(second.status, TaskBindingStatus::Failed);
        assert_eq!(second.exit_code, Some(7));
    }

    let service2 = service();
    session_binding(
        &service2,
        "session-kill-first",
        TaskBindingStatus::Running,
        None,
        None,
    );
    assert_eq!(
        service2
            .record_terminal_exit("session-kill-first", -1)
            .expect("record kill")
            .expect("binding should exist")
            .exit_code,
        Some(-1)
    );
    assert_eq!(
        service2
            .record_terminal_exit("session-kill-first", 9)
            .expect("record real exit")
            .expect("binding should exist")
            .exit_code,
        Some(9)
    );
}

#[test]
fn test_normalize_plan_path_unifies_windows_and_wsl_drive_paths() {
    assert_eq!(
        normalize_plan_path(r"D:\repo\.claude\plans\Plan.md"),
        "d:/repo/.claude/plans/plan.md"
    );
    assert_eq!(
        normalize_plan_path("/mnt/d/repo/.claude/plans/Plan.md"),
        "d:/repo/.claude/plans/plan.md"
    );
    assert_eq!(
        normalize_plan_path(r"\\wsl.localhost\Ubuntu\mnt\d\repo\.claude\plans\Plan.md"),
        "d:/repo/.claude/plans/plan.md"
    );
    assert_eq!(
        normalize_plan_path(r"\\wsl$\Ubuntu\mnt\D\repo\.claude\plans\Plan.md"),
        "d:/repo/.claude/plans/plan.md"
    );
    assert_eq!(
        normalize_plan_path(r"\\?\D:\repo\.claude\plans\Plan.md"),
        "d:/repo/.claude/plans/plan.md"
    );
}

#[test]
fn test_normalize_plan_path_ignores_mid_path_mnt_decoy() {
    // 旧实现在任意位置 find("/mnt/")，会把 /home/u/mnt/a/foo 误转成 a:/foo。
    assert_eq!(
        normalize_plan_path("/home/u/mnt/a/foo/plan.md"),
        "/home/u/mnt/a/foo/plan.md"
    );
    assert_eq!(
        normalize_plan_path(r"D:\work\mnt\c\plan.md"),
        "d:/work/mnt/c/plan.md"
    );
    assert_eq!(
        normalize_plan_path(r"\\wsl.localhost\Ubuntu\home\u\mnt\a\Plan.md"),
        "/wsl.localhost/Ubuntu/home/u/mnt/a/Plan.md"
    );
}

#[test]
fn test_normalize_plan_path_keeps_wsl_linux_case() {
    assert_eq!(
        normalize_plan_path("/home/User/repo/.claude/plans/Plan.md/"),
        "/home/User/repo/.claude/plans/Plan.md"
    );
    // 非挂载盘的 WSL UNC 保持历史输出形式（只合并斜杠），不改大小写。
    assert_eq!(
        normalize_plan_path(r"\\wsl.localhost\Ubuntu\home\User\Plan.md"),
        "/wsl.localhost/Ubuntu/home/User/Plan.md"
    );
    assert_eq!(normalize_plan_path("/mnt/d"), "/mnt/d");
}

#[test]
fn test_register_leader_is_idempotent_by_plan_and_project() {
    let service = service();
    let first = service
        .register_plan_leader(RegisterPlanLeaderRequest {
            plan_path: r"D:\repo\.claude\plans\plan.md".into(),
            project_path: "D:/repo".into(),
            title: Some("First".into()),
            prompt: None,
            session_id: Some("pty-1".into()),
            resume_id: None,
            pane_id: None,
            tab_id: None,
            workspace_name: None,
            cli_tool: None,
            metadata: None,
        })
        .expect("register first");
    let second = service
        .register_plan_leader(RegisterPlanLeaderRequest {
            plan_path: "/mnt/d/repo/.claude/plans/plan.md".into(),
            project_path: "D:/repo".into(),
            title: Some("Second".into()),
            prompt: None,
            session_id: Some("pty-2".into()),
            resume_id: Some("resume-2".into()),
            pane_id: None,
            tab_id: None,
            workspace_name: None,
            cli_tool: None,
            metadata: None,
        })
        .expect("register second");

    assert_eq!(first.id, second.id);
    assert_eq!(second.title, "Second");
    assert_eq!(second.session_id.as_deref(), Some("pty-2"));
    assert_eq!(second.resume_id.as_deref(), Some("resume-2"));
}

#[test]
fn test_register_leader_requires_session_id() {
    let service = service();
    let error = service
        .register_plan_leader(RegisterPlanLeaderRequest {
            plan_path: r"D:\repo\.claude\plans\plan.md".into(),
            project_path: "D:/repo".into(),
            title: Some("Leader".into()),
            prompt: None,
            session_id: Some("   ".into()),
            resume_id: None,
            pane_id: None,
            tab_id: None,
            workspace_name: None,
            cli_tool: None,
            metadata: None,
        })
        .expect_err("leader registration without sessionId should fail");

    assert!(error.to_string().contains("requires sessionId"));
}

#[test]
fn test_register_worker_requires_existing_leader() {
    let service = service();
    let result = service.register_plan_worker(RegisterPlanWorkerRequest {
        leader_id: Some("missing".into()),
        plan_path: None,
        session_id: "pty-worker".into(),
        project_path: "D:/repo".into(),
        title: None,
        prompt: None,
        resume_id: None,
        pane_id: None,
        tab_id: None,
        workspace_name: None,
        cli_tool: None,
        worker_kind: None,
        metadata: None,
    });

    assert!(result.is_err());
}

#[test]
fn update_patch_deep_merges_metadata_without_dropping_siblings() {
    let service = service();
    let binding = service
        .create(CreateTaskBindingRequest {
            title: "Worker".into(),
            role: Some(TaskBindingRole::Worker),
            parent_id: None,
            plan_path: None,
            normalized_plan_path: None,
            prompt: None,
            session_id: None,
            resume_id: None,
            pane_id: None,
            tab_id: None,
            todo_id: None,
            project_path: "D:/repo".into(),
            workspace_name: None,
            cli_tool: Some("codex".into()),
            worker_kind: None,
            metadata: Some(serde_json::json!({
                "monitorMode": "worker_report",
                "ui": {
                    "muted": false,
                    "retryOf": "old"
                }
            })),
        })
        .expect("create");

    let updated = service
        .update_patch(
            &binding.id,
            serde_json::json!({
                "metadata": {
                    "ui": {
                        "muted": true,
                        "retryOf": null
                    }
                }
            }),
        )
        .expect("patch");

    let metadata = updated.metadata.expect("metadata");
    assert_eq!(metadata["monitorMode"], "worker_report");
    assert_eq!(metadata["ui"]["muted"], true);
    assert!(metadata["ui"].get("retryOf").is_none());
}

#[test]
fn update_patch_ignores_protected_binding_fields() {
    let service = service();
    let binding = service
        .create(CreateTaskBindingRequest {
            title: "Worker".into(),
            role: Some(TaskBindingRole::Worker),
            parent_id: Some("leader-1".into()),
            plan_path: Some("D:/repo/.claude/plans/plan.md".into()),
            normalized_plan_path: Some("d:/repo/.claude/plans/plan.md".into()),
            prompt: Some("old prompt".into()),
            session_id: Some("pty-old".into()),
            resume_id: Some("resume-old".into()),
            pane_id: Some("pane-old".into()),
            tab_id: Some("tab-old".into()),
            todo_id: None,
            project_path: "D:/repo".into(),
            workspace_name: None,
            cli_tool: Some("codex".into()),
            worker_kind: None,
            metadata: Some(serde_json::json!({ "ui": { "muted": false } })),
        })
        .expect("create");

    let updated = service
        .update_patch(
            &binding.id,
            serde_json::json!({
                "title": "Allowed title",
                "prompt": "allowed prompt",
                "status": "running",
                "progress": 42,
                "role": "leader",
                "parentId": "leader-2",
                "planPath": "D:/other/plan.md",
                "normalizedPlanPath": "d:/other/plan.md",
                "resumeId": "resume-new",
                "sessionId": "pty-new",
                "paneId": "pane-new",
                "tabId": "tab-new",
                "metadata": { "ui": { "muted": true } }
            }),
        )
        .expect("patch");

    // fix(C1) review: 允许字段生效，role/parent/session/pane/tab/plan 等关键字段被忽略。
    assert_eq!(updated.title, "Allowed title");
    assert_eq!(updated.prompt.as_deref(), Some("allowed prompt"));
    assert_eq!(updated.status, TaskBindingStatus::Running);
    assert_eq!(updated.progress, 42);
    assert_eq!(updated.role, TaskBindingRole::Worker);
    assert_eq!(updated.parent_id.as_deref(), Some("leader-1"));
    assert_eq!(
        updated.plan_path.as_deref(),
        Some("D:/repo/.claude/plans/plan.md")
    );
    assert_eq!(
        updated.normalized_plan_path.as_deref(),
        Some("d:/repo/.claude/plans/plan.md")
    );
    assert_eq!(updated.session_id.as_deref(), Some("pty-old"));
    assert_eq!(updated.resume_id.as_deref(), Some("resume-old"));
    assert_eq!(updated.pane_id.as_deref(), Some("pane-old"));
    assert_eq!(updated.tab_id.as_deref(), Some("tab-old"));
    assert_eq!(updated.metadata.unwrap()["ui"]["muted"], true);
}

#[test]
fn append_metadata_array_item_preserves_fields_and_trims_oldest() {
    let service = service();
    let binding = service
        .create(CreateTaskBindingRequest {
            title: "Leader".into(),
            role: Some(TaskBindingRole::Leader),
            parent_id: None,
            plan_path: None,
            normalized_plan_path: None,
            prompt: None,
            session_id: Some("leader-session".into()),
            resume_id: None,
            pane_id: None,
            tab_id: None,
            todo_id: None,
            project_path: "D:/repo".into(),
            workspace_name: None,
            cli_tool: Some("claude".into()),
            worker_kind: None,
            metadata: Some(serde_json::json!({ "kept": true })),
        })
        .expect("create");

    for index in 0..3 {
        service
            .append_metadata_array_item(
                &binding.id,
                "events",
                serde_json::json!({ "index": index }),
                2,
            )
            .expect("append event");
    }

    let updated = service.get(&binding.id).unwrap().unwrap();
    let metadata = updated.metadata.expect("metadata");
    assert_eq!(metadata["kept"], true);
    assert_eq!(metadata["events"].as_array().unwrap().len(), 2);
    assert_eq!(metadata["events"][0]["index"], 1);
    assert_eq!(metadata["events"][1]["index"], 2);
}

#[test]
fn test_reconcile_marks_dead_running_worker_waiting_without_clearing_pane() {
    let service = service();
    let leader = service
        .register_plan_leader(RegisterPlanLeaderRequest {
            plan_path: "D:/repo/.claude/plans/plan.md".into(),
            project_path: "D:/repo".into(),
            title: None,
            prompt: None,
            session_id: Some("pty-leader".into()),
            resume_id: None,
            pane_id: Some("pane-leader".into()),
            tab_id: None,
            workspace_name: None,
            cli_tool: None,
            metadata: None,
        })
        .expect("leader");
    let worker = service
        .register_plan_worker(RegisterPlanWorkerRequest {
            leader_id: Some(leader.id.clone()),
            plan_path: None,
            session_id: "pty-worker".into(),
            project_path: "D:/repo".into(),
            title: None,
            prompt: None,
            resume_id: None,
            pane_id: Some("pane-worker".into()),
            tab_id: Some("tab-worker".into()),
            workspace_name: None,
            cli_tool: None,
            worker_kind: None,
            metadata: None,
        })
        .expect("worker");

    let result = service
        .reconcile_plan_collaboration(
            PlanCollaborationKey {
                leader_id: Some(leader.id),
                plan_path: None,
                normalized_plan_path: None,
            },
            Vec::new(),
            false,
        )
        .expect("reconcile");

    let reconciled_worker = result
        .workers
        .iter()
        .find(|item| item.id == worker.id)
        .expect("worker result");
    assert_eq!(reconciled_worker.status, TaskBindingStatus::Waiting);
    assert_eq!(reconciled_worker.pane_id.as_deref(), Some("pane-worker"));
    assert!(!reconciled_worker.is_live);
}

fn register_test_leader(service: &TaskBindingService) -> TaskBinding {
    service
        .register_plan_leader(RegisterPlanLeaderRequest {
            plan_path: "D:/repo/.claude/plans/plan.md".into(),
            project_path: "D:/repo".into(),
            title: None,
            prompt: None,
            session_id: Some("pty-leader".into()),
            resume_id: None,
            pane_id: None,
            tab_id: None,
            workspace_name: None,
            cli_tool: None,
            metadata: None,
        })
        .expect("leader")
}

fn worker_request(
    leader_id: &str,
    session_id: &str,
    worker_kind: Option<&str>,
) -> RegisterPlanWorkerRequest {
    RegisterPlanWorkerRequest {
        leader_id: Some(leader_id.to_string()),
        plan_path: None,
        session_id: session_id.to_string(),
        project_path: "D:/repo".into(),
        title: None,
        prompt: None,
        resume_id: None,
        pane_id: None,
        tab_id: None,
        workspace_name: None,
        cli_tool: None,
        worker_kind: worker_kind.map(str::to_string),
        metadata: None,
    }
}

#[test]
fn test_register_worker_kind_reviewer_visible_without_verbose() {
    let service = service();
    let leader = register_test_leader(&service);
    let worker = service
        .register_plan_worker(worker_request(&leader.id, "pty-reviewer", Some("reviewer")))
        .expect("register reviewer");
    assert_eq!(worker.worker_kind.as_deref(), Some("reviewer"));

    let collaboration = service
        .get_plan_collaboration(
            PlanCollaborationKey {
                leader_id: Some(leader.id),
                plan_path: None,
                normalized_plan_path: None,
            },
            false,
        )
        .expect("collaboration");
    let entry = collaboration
        .workers
        .iter()
        .find(|item| item.id == worker.id)
        .expect("worker entry");
    // 常驻投影：verbose=false 也能看到 workerKind。
    assert_eq!(entry.worker_kind.as_deref(), Some("reviewer"));
}

#[test]
fn test_register_worker_kind_defaults_to_none() {
    let service = service();
    let leader = register_test_leader(&service);
    let worker = service
        .register_plan_worker(worker_request(&leader.id, "pty-plain", None))
        .expect("register worker");
    assert_eq!(worker.worker_kind, None);
}

#[test]
fn test_register_worker_kind_unknown_value_falls_back_to_none() {
    let service = service();
    let leader = register_test_leader(&service);
    let worker = service
        .register_plan_worker(worker_request(&leader.id, "pty-odd", Some("auditor")))
        .expect("register worker");
    assert_eq!(worker.worker_kind, None);
}
