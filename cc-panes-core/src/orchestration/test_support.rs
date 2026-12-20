//! `orchestration` 单元测试夹具。照抄自 src-tauri
//! `orchestrator_service/test_support.rs` 的同名夹具（只改了路径），两边测试看到的数据一致。
use std::sync::Arc;

use super::directive_queue::{DirectiveKind, PendingDirective};
use super::report_queue::{
    enqueue_pending_report_at_attempt, PendingEnqueueResult, PendingReportMap,
};
use crate::models::task_binding::{TaskBinding, TaskBindingStatus};
use crate::services::terminal_service::{SessionStatus, SessionStatusInfo};

pub(super) fn wait_test_status(session_id: &str, status: SessionStatus) -> SessionStatusInfo {
    SessionStatusInfo {
        session_id: session_id.to_string(),
        status,
        status_source: None,
        last_output_at: 0,
        pid: Some(1),
        exit_code: None,
        current_tool_name: None,
        current_tool_use_id: None,
        current_tool_summary: None,
        updated_at: 0,
        osc_progress: None,
        resource_policy: None,
        job_memory_warning: None,
        runtime_kind: None,
        wsl_distro: None,
        heavy_queue: None,
    }
}

pub(super) fn directive_test_service() -> Arc<crate::services::TaskBindingService> {
    let db = Arc::new(crate::repository::Database::new_fallback().expect("fallback database"));
    Arc::new(crate::services::TaskBindingService::new(Arc::new(
        crate::repository::TaskBindingRepository::new(db),
    )))
}

pub(super) fn register_directive_plan(
    service: &crate::services::TaskBindingService,
    worker_sessions: &[&str],
) -> (TaskBinding, Vec<TaskBinding>) {
    use crate::models::task_binding::{RegisterPlanLeaderRequest, RegisterPlanWorkerRequest};

    let leader = service
        .register_plan_leader(RegisterPlanLeaderRequest {
            plan_path: "D:/repo/.claude/plans/directive.md".to_string(),
            project_path: "D:/repo".to_string(),
            title: Some("Directive leader".to_string()),
            prompt: None,
            session_id: Some("leader-session".to_string()),
            resume_id: None,
            pane_id: None,
            tab_id: None,
            workspace_name: None,
            cli_tool: None,
            metadata: Some(serde_json::json!({ "kept": true })),
        })
        .expect("register leader");
    let workers = worker_sessions
        .iter()
        .map(|session_id| {
            service
                .register_plan_worker(RegisterPlanWorkerRequest {
                    leader_id: Some(leader.id.clone()),
                    plan_path: None,
                    session_id: (*session_id).to_string(),
                    project_path: "D:/repo".to_string(),
                    title: None,
                    prompt: None,
                    resume_id: None,
                    pane_id: None,
                    tab_id: None,
                    workspace_name: None,
                    cli_tool: None,
                    worker_kind: None,
                    metadata: None,
                })
                .expect("register worker")
        })
        .collect();
    (leader, workers)
}

pub(super) fn test_pending_directive(
    leader_id: &str,
    worker_id: &str,
    session_id: &str,
    message_key: &str,
    queued_at: std::time::Instant,
) -> PendingDirective {
    PendingDirective {
        id: uuid::Uuid::new_v4().to_string(),
        kind: DirectiveKind::LeaderDirective,
        leader_binding_id: leader_id.to_string(),
        worker_binding_id: worker_id.to_string(),
        worker_session_id: session_id.to_string(),
        workspace_id: "workspace-test".to_string(),
        message: format!("message-{message_key}"),
        submit: true,
        attempt: 0,
        queued_at,
        tab_route: None,
    }
}

pub(super) fn test_pending_report_worker(id: &str) -> TaskBinding {
    TaskBinding {
        id: id.to_string(),
        title: format!("worker-{id}"),
        role: crate::models::task_binding::TaskBindingRole::Worker,
        parent_id: Some("leader-1".to_string()),
        plan_path: None,
        normalized_plan_path: None,
        prompt: None,
        session_id: Some(format!("session-{id}")),
        resume_id: None,
        pane_id: None,
        tab_id: None,
        todo_id: None,
        project_path: "D:/repo".to_string(),
        workspace_name: None,
        cli_tool: "codex".to_string(),
        status: TaskBindingStatus::Completed,
        report_revision: 0,
        progress: 100,
        completion_summary: Some(format!("summary-{id}")),
        exit_code: None,
        sort_order: 0,
        worker_kind: None,
        metadata: None,
        created_at: "2026-07-04T00:00:00Z".to_string(),
        updated_at: "2026-07-04T00:00:00Z".to_string(),
    }
}

/// 同 src-tauri `collaboration/reports.rs` 的测试辅助：attempt 固定为 0。
pub(super) fn enqueue_pending_report(
    map: &mut PendingReportMap,
    leader_session_id: &str,
    worker: TaskBinding,
    now: std::time::Instant,
) -> PendingEnqueueResult {
    enqueue_pending_report_at_attempt(map, leader_session_id, worker, 0, now)
}
