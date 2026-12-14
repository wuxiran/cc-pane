//! `collaboration/directives.rs` 的单元测试（docs/123 S6 第三片）：实现搬进了 `cc-panes-orchestrator`，这些测试
//! 要 src-tauri 的测试夹具（`test_support`：`TestApp` / `AppState::for_test`），原样留在桌面。
//! 外层补齐原文件的作用域（被测模块 + 原文件的导入），内层 `mod tests` 逐字未改。
use super::*;
use cc_panes_orchestrator::service::directives::*;

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;

    #[tokio::test]
    async fn idle_directive_delivers_immediately_and_records_trace() {
        let service = directive_test_service();
        let (leader, workers) = register_directive_plan(&service, &["worker-idle"]);
        let backend = Arc::new(DirectiveTestBackend::default());
        backend.set_status("worker-idle", SessionStatus::Idle);
        let runtime = directive_test_runtime(backend.clone(), service.clone());
        let directive = test_pending_directive(
            &leader.id,
            &workers[0].id,
            "worker-idle",
            &leader.id,
            std::time::Instant::now(),
        );

        assert!(matches!(
            dispatch_directive(runtime, directive, DirectiveDeliverySource::Initial).await,
            DirectiveAttempt::Delivered
        ));
        assert_eq!(
            backend.submits(),
            vec![(
                "worker-idle".to_string(),
                "[leader-directive] message-".to_string() + &leader.id
            )]
        );
        let persisted = service.get(&leader.id).unwrap().unwrap();
        let metadata = persisted.metadata.expect("leader metadata");
        assert_eq!(metadata["kept"], true);
        assert_eq!(metadata["directiveEvents"][0]["type"], "delivered");
    }

    #[tokio::test]
    async fn failed_directive_status_emits_a_failed_pipe_event() {
        for (session_id, status) in [
            ("worker-exited", Some(SessionStatus::Exited)),
            ("worker-missing", None),
        ] {
            let service = directive_test_service();
            let (leader, workers) = register_directive_plan(&service, &[session_id]);
            let backend = Arc::new(DirectiveTestBackend::default());
            if let Some(status) = status {
                backend.set_status(session_id, status);
            }
            let (runtime, events) = directive_test_runtime_with_events(backend, service);
            let directive = test_pending_directive(
                &leader.id,
                &workers[0].id,
                session_id,
                &leader.id,
                std::time::Instant::now(),
            );

            assert!(matches!(
                dispatch_directive(runtime, directive, DirectiveDeliverySource::Initial).await,
                DirectiveAttempt::Failed(_)
            ));
            let events = events.lock().unwrap_or_else(|error| error.into_inner());
            assert_eq!(events.len(), 1);
            assert_eq!(events[0]["kind"], "message");
            assert_eq!(events[0]["phase"], "failed");
            assert_eq!(events[0]["fromBinding"], leader.id);
            assert_eq!(events[0]["toBinding"], workers[0].id);
        }
    }

    #[tokio::test]
    async fn draft_directive_uses_bracketed_paste_without_cr() {
        let service = directive_test_service();
        let (leader, workers) = register_directive_plan(&service, &["worker-draft"]);
        let backend = Arc::new(DirectiveTestBackend::default());
        backend.set_status("worker-draft", SessionStatus::Idle);
        let runtime = directive_test_runtime(backend.clone(), service);
        let mut directive = test_pending_directive(
            &leader.id,
            &workers[0].id,
            "worker-draft",
            &leader.id,
            std::time::Instant::now(),
        );
        directive.message = "line one\nline two".to_string();
        directive.submit = false;

        assert!(matches!(
            dispatch_directive(runtime, directive, DirectiveDeliverySource::Initial).await,
            DirectiveAttempt::Delivered
        ));
        let writes = backend.writes();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].0, "worker-draft");
        assert_eq!(
            writes[0].1,
            "\x1b[200~[leader-directive] line one\nline two\x1b[201~"
        );
        assert!(!writes[0].1.contains('\r'));
        assert!(backend.submits().is_empty());
    }

    #[tokio::test]
    async fn busy_directive_redelivers_on_idle_transition_broadcast() {
        let service = directive_test_service();
        let (leader, workers) = register_directive_plan(&service, &["worker-busy"]);
        let backend = Arc::new(DirectiveTestBackend::default());
        backend.set_status("worker-busy", SessionStatus::Thinking);
        let runtime = directive_test_runtime(backend.clone(), service.clone());
        runtime.session_state_machine.on_event(
            "worker-busy",
            &cc_cli_adapters::CcPaneEvent::PromptBefore,
            None,
            &serde_json::json!({}),
        );
        let transitions = runtime.session_state_machine.subscribe_transitions();
        let consumer = tokio::spawn(run_pending_directive_transition_consumer(
            runtime.clone(),
            transitions,
        ));
        let directive = test_pending_directive(
            &leader.id,
            &workers[0].id,
            "worker-busy",
            &leader.id,
            std::time::Instant::now(),
        );

        assert!(matches!(
            dispatch_directive(runtime.clone(), directive, DirectiveDeliverySource::Initial).await,
            DirectiveAttempt::Queued
        ));
        assert_eq!(
            runtime.pending_directives.lock().unwrap()["worker-busy"].len(),
            1
        );

        backend.set_status("worker-busy", SessionStatus::Idle);
        runtime.session_state_machine.on_event(
            "worker-busy",
            &cc_cli_adapters::CcPaneEvent::TurnEnd,
            None,
            &serde_json::json!({}),
        );
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                let event_count = service
                    .get(&leader.id)
                    .ok()
                    .flatten()
                    .and_then(|binding| binding.metadata)
                    .and_then(|metadata| {
                        metadata["directiveEvents"]
                            .as_array()
                            .map(|events| events.len())
                    })
                    .unwrap_or(0);
                if !backend.submits().is_empty() && event_count >= 2 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("idle transition should redeliver");
        consumer.abort();

        assert!(!runtime
            .pending_directives
            .lock()
            .unwrap()
            .contains_key("worker-busy"));
        let metadata = service
            .get(&leader.id)
            .unwrap()
            .unwrap()
            .metadata
            .expect("leader metadata");
        let event_types = metadata["directiveEvents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["type"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(event_types, vec!["queued", "redelivered"]);
    }

    #[tokio::test]
    async fn plan_targets_gate_each_worker_independently() {
        let service = directive_test_service();
        let (leader, workers) = register_directive_plan(&service, &["worker-idle", "worker-busy"]);
        let backend = Arc::new(DirectiveTestBackend::default());
        backend.set_status("worker-idle", SessionStatus::Idle);
        backend.set_status("worker-busy", SessionStatus::ToolRunning);
        let runtime = directive_test_runtime(backend, service.clone());
        let (_, targets) =
            resolve_directive_targets(&service, "leader-session", None, Some(&leader.id))
                .expect("plan targets");

        let mut delivered = Vec::new();
        let mut queued = Vec::new();
        for target in targets {
            let session_id = target.session_id.unwrap();
            let directive = test_pending_directive(
                &leader.id,
                &target.worker_binding_id,
                &session_id,
                &leader.id,
                std::time::Instant::now(),
            );
            match dispatch_directive(runtime.clone(), directive, DirectiveDeliverySource::Initial)
                .await
            {
                DirectiveAttempt::Delivered => delivered.push(session_id),
                DirectiveAttempt::Queued => queued.push(session_id),
                DirectiveAttempt::Failed(reason) => panic!("unexpected failure: {reason}"),
            }
        }

        assert_eq!(delivered, vec!["worker-idle"]);
        assert_eq!(queued, vec!["worker-busy"]);
        assert_eq!(workers.len(), 2);
    }

    // ---- docs/121 3.2 特征测试：队列纯逻辑与目标解析搬进 core 之前锁住现状 ----
}
