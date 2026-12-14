//! `collaboration/reports.rs` 的单元测试（docs/123 S6 第三片）：实现搬进了 `cc-panes-orchestrator`，这些测试
//! 要 src-tauri 的测试夹具（`test_support`：`TestApp` / `AppState::for_test`），原样留在桌面。
//! 外层补齐原文件的作用域（被测模块 + 原文件的导入），内层 `mod tests` 逐字未改。
use super::*;
use cc_panes_core::orchestration::report_queue::is_delivery_failure_reason;
use cc_panes_core::orchestration::report_queue::pending_level_action;
use cc_panes_orchestrator::service::reports::*;

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;

    #[test]
    fn superseded_pending_report_is_not_delivery_failure() {
        assert!(!is_delivery_failure_reason("superseded"));
        assert!(is_delivery_failure_reason("expired"));
        assert!(is_delivery_failure_reason("leader-exited"));

        let db = Arc::new(
            cc_panes_core::repository::Database::new_fallback().expect("fallback database"),
        );
        let service = crate::services::TaskBindingService::new(Arc::new(
            cc_panes_core::repository::TaskBindingRepository::new(db),
        ));
        let worker = service
            .create(crate::models::task_binding::CreateTaskBindingRequest {
                title: "worker".to_string(),
                role: Some(crate::models::task_binding::TaskBindingRole::Worker),
                parent_id: Some("leader-1".to_string()),
                plan_path: None,
                normalized_plan_path: None,
                prompt: None,
                session_id: Some("worker-session".to_string()),
                resume_id: None,
                pane_id: None,
                tab_id: None,
                todo_id: None,
                project_path: "D:/repo".to_string(),
                workspace_name: None,
                cli_tool: Some("codex".to_string()),
                worker_kind: None,
                metadata: Some(serde_json::json!({ "kept": true })),
            })
            .expect("create worker binding");
        let now = std::time::Instant::now();
        let mut map = PendingReportMap::new();
        enqueue_pending_report(&mut map, "leader-s", worker.clone(), now);
        let mut updated = worker.clone();
        updated.completion_summary = Some("newer".to_string());
        updated.report_revision += 1;
        let result = enqueue_pending_report(&mut map, "leader-s", updated, now);
        assert_eq!(record_dropped_pending_reports(&service, &result.dropped), 0);
        let persisted = service
            .get(&worker.id)
            .expect("load binding")
            .expect("binding exists");
        assert_eq!(persisted.metadata.expect("metadata")["kept"], true);
        assert!(!is_delivery_failure_reason("superseded"));
    }

    #[test]
    fn report_failure_event_claim_is_idempotent_by_correlation_and_attempt() {
        let failures = Mutex::new(FailedReportCache::default());
        assert!(claim_report_failure(&failures, "correlation-1", 3));
        assert!(!claim_report_failure(&failures, "correlation-1", 3));
        assert!(claim_report_failure(&failures, "correlation-1", 4));
        assert!(claim_report_failure(&failures, "correlation-2", 3));
    }

    #[test]
    fn ttl_drop_during_enqueue_is_persisted_in_worker_metadata() {
        use crate::models::task_binding::{CreateTaskBindingRequest, TaskBindingRole};

        let db = Arc::new(
            cc_panes_core::repository::Database::new_fallback().expect("fallback database"),
        );
        let service = crate::services::TaskBindingService::new(Arc::new(
            cc_panes_core::repository::TaskBindingRepository::new(db),
        ));
        let worker = service
            .create(CreateTaskBindingRequest {
                title: "worker".to_string(),
                role: Some(TaskBindingRole::Worker),
                parent_id: Some("leader-1".to_string()),
                plan_path: None,
                normalized_plan_path: None,
                prompt: None,
                session_id: Some("worker-session".to_string()),
                resume_id: None,
                pane_id: None,
                tab_id: None,
                todo_id: None,
                project_path: "D:/repo".to_string(),
                workspace_name: None,
                cli_tool: Some("codex".to_string()),
                worker_kind: None,
                metadata: Some(serde_json::json!({ "kept": true })),
            })
            .expect("create worker binding");
        let now = std::time::Instant::now();
        let mut map = PendingReportMap::new();
        enqueue_pending_report(&mut map, "leader-s", worker.clone(), now);
        let later = now + std::time::Duration::from_secs(PENDING_REPORT_TTL_SECS + 1);

        let result = enqueue_pending_report(&mut map, "leader-s", worker.clone(), later);
        assert_eq!(record_dropped_pending_reports(&service, &result.dropped), 1);
        assert_eq!(result.queue_len, 1);

        let persisted = service
            .get(&worker.id)
            .expect("load binding")
            .expect("binding exists");
        let metadata = persisted.metadata.expect("metadata");
        assert_eq!(metadata["kept"], true);
        assert_eq!(metadata["reportDropped"], true);
    }

    #[test]
    fn level_scan_uses_automatic_submit_status_and_flushes_once() {
        let state_machine = cc_panes_core::services::SessionStateMachine::new();
        let sid = "leader-stale";
        state_machine.on_event(
            sid,
            &cc_cli_adapters::CcPaneEvent::PromptBefore,
            None,
            &serde_json::json!({}),
        );
        let snapshot = state_machine.snapshot(sid).expect("state entry");
        let query_time = snapshot.last_hook_event_at
            + std::time::Duration::from_secs(
                cc_panes_core::constants::session_state::STALE_BUSY_TIMEOUT_SECS + 1,
            );
        let effective = state_machine.status_for_automatic_submit_at(
            sid,
            SessionStatus::Idle,
            true,
            query_time,
        );
        assert_eq!(
            pending_level_action(Some(effective)),
            PendingFlushAction::Flush
        );

        let now = std::time::Instant::now();
        let map = Arc::new(Mutex::new(PendingReportMap::new()));
        enqueue_pending_report(
            &mut map.lock().expect("queue lock"),
            sid,
            test_pending_report_worker("worker-once"),
            now,
        );

        let take = |map: Arc<Mutex<PendingReportMap>>| {
            std::thread::spawn(move || {
                take_pending_reports(&mut map.lock().expect("queue lock"), sid, now)
                    .reports
                    .len()
            })
        };
        let edge = take(map.clone());
        let level = take(map);
        assert_eq!(
            edge.join().expect("edge trigger") + level.join().expect("level trigger"),
            1
        );
    }

    #[test]
    fn leader_report_result_serialization_keeps_legacy_format() {
        let sent = serde_json::to_string(&LeaderReportResult::sent()).unwrap();
        assert!(!sent.contains("queued"));

        let skipped = serde_json::to_string(&LeaderReportResult::skipped("leader busy")).unwrap();
        assert!(!skipped.contains("queued"));
        assert!(skipped.contains("\"skipReason\":\"leader busy\""));

        let queued = serde_json::to_string(&LeaderReportResult::queued("leader busy")).unwrap();
        assert!(queued.contains("\"queued\":true"));
        assert!(queued.contains("\"skipReason\":\"leader busy\""));
    }

    #[test]
    fn test_sanitize_pty_line_replaces_line_breaks_and_controls() {
        let sanitized = sanitize_pty_line("done\nline\rmore\x1b[31m", 500);

        assert!(!sanitized.contains('\r'));
        assert!(!sanitized.contains('\n'));
        assert!(sanitized.chars().all(|ch| ch == '\t' || ch >= ' '));
        assert_eq!(sanitized, "done | line | more[31m");
    }

    #[test]
    fn test_sanitize_pty_line_truncates_to_max_chars() {
        let input = "a".repeat(600);
        let sanitized = sanitize_pty_line(&input, 500);

        assert_eq!(sanitized.chars().count(), 500);
    }

    // ---- docs/121 3.2 特征测试：队列纯逻辑搬进 core 之前锁住现状 ----
}
