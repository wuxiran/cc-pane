//! 会话状态查询与 wait_for_session：调用方会话解析、状态查询（含待批准探测）与 JSON 投影、
//! wait 观测与等待循环、自动提交用的状态读取。
use super::*;

pub(super) fn adjust_session_status_info_for_query(
    state_machine: &cc_panes_core::services::SessionStateMachine,
    status: &mut SessionStatusInfo,
) {
    let effective = state_machine.status_for_query(&status.session_id, status.status);
    if effective != status.status {
        status.status = effective;
        status.current_tool_name = None;
        status.current_tool_use_id = None;
        status.current_tool_summary = None;
    }
}

pub(super) fn resolve_caller_session_id(
    state: &AppState,
    extensions: &Extensions,
) -> std::result::Result<String, String> {
    resolve_caller_session_id_for(state, extensions, "send_to_worker")
}

pub(super) fn resolve_caller_session_id_for(
    state: &AppState,
    extensions: &Extensions,
    operation: &str,
) -> std::result::Result<String, String> {
    let launch_id = caller_launch_id_from_extensions(extensions)
        .ok_or_else(|| format!("拒绝 {}：调用方缺少 launchId 身份上下文", operation))?;
    if let Some(session_id) = state
        .terminal_backend
        .backend()
        .find_session_id_by_launch_id(&launch_id)
        .map_err(|error| format!("解析调用方 launchId 失败: {}", error))?
    {
        return Ok(session_id);
    }
    state
        .launch_history_service
        .find_by_launch_id(&launch_id)
        .map_err(|error| format!("查询调用方 launch history 失败: {}", error))?
        .and_then(|record| record.pty_session_id)
        .ok_or_else(|| {
            format!(
                "拒绝 {}：launchId '{}' 未关联活动会话",
                operation, launch_id
            )
        })
}

/// Status as reported to MCP callers, plus the visible approval question when a
/// hook-less CLI is blocked on an approval dialog (issue #64-#4).
pub(super) struct QueriedSessionStatus {
    pub(super) info: SessionStatusInfo,
    pub(super) pending_approval: Option<String>,
}

/// Upgrades a live status to `waitingInput` when the rendered screen currently
/// shows an approval dialog. Output read failures keep the original status.
async fn probe_pending_approval(state: &AppState, info: &mut SessionStatusInfo) -> Option<String> {
    if !pending_approval::status_may_hide_approval(info.status) {
        return None;
    }
    let sid = info.session_id.clone();
    let output = backend_call(state, move |backend| {
        backend.get_session_output(&sid, pending_approval::APPROVAL_SCAN_LINES)
    })
    .await
    .ok()?;
    let prompt = pending_approval::detect_pending_approval(&output.lines)?;
    info.status = SessionStatus::WaitingInput;
    Some(prompt)
}

pub(super) async fn query_all_session_statuses(
    state: &AppState,
) -> std::result::Result<Vec<SessionStatusInfo>, String> {
    let mut statuses = backend_call(state, |backend| backend.get_all_status()).await?;
    for status in &mut statuses {
        adjust_session_status_info_for_query(&state.session_state_machine, status);
    }
    Ok(statuses)
}

pub(super) async fn query_all_session_statuses_detailed(
    state: &AppState,
) -> std::result::Result<Vec<QueriedSessionStatus>, String> {
    let statuses = backend_call(state, |backend| backend.get_all_status()).await?;
    let mut result = Vec::with_capacity(statuses.len());
    for mut info in statuses {
        adjust_session_status_info_for_query(&state.session_state_machine, &mut info);
        let pending_approval = probe_pending_approval(state, &mut info).await;
        result.push(QueriedSessionStatus {
            info,
            pending_approval,
        });
    }
    Ok(result)
}

pub(super) async fn query_session_status_detailed(
    state: &AppState,
    session_id: &str,
) -> std::result::Result<Option<QueriedSessionStatus>, String> {
    let sid = session_id.to_string();
    let status = backend_call(state, move |backend| backend.get_session_status(&sid)).await?;
    let Some(mut info) = status else {
        return Ok(None);
    };
    adjust_session_status_info_for_query(&state.session_state_machine, &mut info);
    let pending_approval = probe_pending_approval(state, &mut info).await;
    Ok(Some(QueriedSessionStatus {
        info,
        pending_approval,
    }))
}

pub(super) async fn query_session_status(
    state: &AppState,
    session_id: &str,
) -> std::result::Result<Option<SessionStatusInfo>, String> {
    Ok(query_session_status_detailed(state, session_id)
        .await?
        .map(|status| status.info))
}

/// MCP JSON for one session. Tool fields are only present while a tool is
/// running / awaiting permission, so callers can tell what a blocked worker wants.
pub(super) fn session_status_json(status: &QueriedSessionStatus) -> serde_json::Value {
    let info = &status.info;
    let mut value = serde_json::json!({
        "sessionId": info.session_id,
        "status": info.status,
        "lastOutputAt": info.last_output_at,
    });
    for (key, field) in [
        ("currentToolName", &info.current_tool_name),
        ("currentToolSummary", &info.current_tool_summary),
        ("pendingApproval", &status.pending_approval),
    ] {
        if let Some(field) = field {
            value[key] = serde_json::Value::String(field.clone());
        }
    }
    if let Some(exit_code) = info.exit_code {
        value["exitCode"] = serde_json::json!(exit_code);
    }
    value
}

const WAIT_FOR_SESSION_DEFAULT_TIMEOUT_MS: u64 = 180_000;
const WAIT_FOR_SESSION_MIN_TIMEOUT_MS: u64 = 1_000;
const WAIT_FOR_SESSION_MAX_TIMEOUT_MS: u64 = 570_000;
const WAIT_FOR_SESSION_RECHECK_SECS: u64 = 15;

pub(super) fn normalized_wait_timeout_ms(timeout_ms: Option<u64>) -> u64 {
    timeout_ms
        .unwrap_or(WAIT_FOR_SESSION_DEFAULT_TIMEOUT_MS)
        .clamp(
            WAIT_FOR_SESSION_MIN_TIMEOUT_MS,
            WAIT_FOR_SESSION_MAX_TIMEOUT_MS,
        )
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct WaitForSessionResult {
    pub(super) satisfied: bool,
    pub(super) final_status: SessionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) blocked_reason: Option<String>,
    pub(super) waited_ms: u64,
    pub(super) turn_seq: u64,
}

enum WaitObservation {
    Done(WaitForSessionResult),
    Continue {
        final_status: SessionStatus,
        turn_seq: u64,
    },
}

fn observe_wait_status(
    state_machine: &cc_panes_core::services::SessionStateMachine,
    session_id: &str,
    wait_for: &[SessionStatus],
    status: Option<SessionStatusInfo>,
    waited_ms: u64,
) -> std::result::Result<WaitObservation, String> {
    let turn_seq = state_machine
        .snapshot(session_id)
        .map_or(0, |entry| entry.turn_seq);
    let Some(status) = status else {
        if wait_for.contains(&SessionStatus::Exited) {
            return Ok(WaitObservation::Done(WaitForSessionResult {
                satisfied: true,
                final_status: SessionStatus::Exited,
                blocked_reason: None,
                waited_ms,
                turn_seq,
            }));
        }
        return Err(format!("会话 '{}' 不存在", session_id));
    };

    if wait_for.contains(&status.status) {
        return Ok(WaitObservation::Done(WaitForSessionResult {
            satisfied: true,
            final_status: status.status,
            blocked_reason: None,
            waited_ms,
            turn_seq,
        }));
    }

    let blocked_reason = match status.status {
        SessionStatus::WaitingInput => Some("waiting-input"),
        SessionStatus::Error => Some("error"),
        _ => None,
    };
    if let Some(blocked_reason) = blocked_reason {
        return Ok(WaitObservation::Done(WaitForSessionResult {
            satisfied: false,
            final_status: status.status,
            blocked_reason: Some(blocked_reason.to_string()),
            waited_ms,
            turn_seq,
        }));
    }

    Ok(WaitObservation::Continue {
        final_status: status.status,
        turn_seq,
    })
}

pub(super) async fn wait_for_session_with_query<F, Fut>(
    state_machine: Arc<cc_panes_core::services::SessionStateMachine>,
    session_id: String,
    wait_for: Vec<SessionStatus>,
    timeout: std::time::Duration,
    mut query: F,
) -> std::result::Result<WaitForSessionResult, String>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = std::result::Result<Option<SessionStatusInfo>, String>>,
{
    let started = std::time::Instant::now();
    if let WaitObservation::Done(result) =
        observe_wait_status(&state_machine, &session_id, &wait_for, query().await?, 0)?
    {
        return Ok(result);
    }

    // 先订阅再重查，覆盖第一次快照与订阅建立之间发生的跃迁。
    let mut transitions = state_machine.subscribe_transitions();
    if let WaitObservation::Done(result) = observe_wait_status(
        &state_machine,
        &session_id,
        &wait_for,
        query().await?,
        started.elapsed().as_millis() as u64,
    )? {
        return Ok(result);
    }

    let deadline = tokio::time::Instant::now() + timeout;
    let mut recheck = tokio::time::interval(std::time::Duration::from_secs(
        WAIT_FOR_SESSION_RECHECK_SECS,
    ));
    recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    recheck.tick().await;

    loop {
        enum Wake {
            Transition(
                std::result::Result<
                    cc_panes_core::services::StateTransition,
                    tokio::sync::broadcast::error::RecvError,
                >,
            ),
            Recheck,
            Timeout,
        }

        let wake = tokio::select! {
            transition = transitions.recv() => Wake::Transition(transition),
            _ = recheck.tick() => Wake::Recheck,
            _ = tokio::time::sleep_until(deadline) => Wake::Timeout,
        };
        let timed_out = matches!(&wake, Wake::Timeout);
        match wake {
            Wake::Transition(Ok(transition)) if transition.pty_session_id != session_id => {
                continue;
            }
            Wake::Transition(Err(tokio::sync::broadcast::error::RecvError::Closed)) => {
                return Err("会话状态广播已关闭".to_string());
            }
            Wake::Transition(Ok(_))
            | Wake::Transition(Err(tokio::sync::broadcast::error::RecvError::Lagged(_)))
            | Wake::Recheck
            | Wake::Timeout => {}
        }

        let waited_ms = started.elapsed().as_millis() as u64;
        match observe_wait_status(
            &state_machine,
            &session_id,
            &wait_for,
            query().await?,
            waited_ms,
        )? {
            WaitObservation::Done(result) => return Ok(result),
            WaitObservation::Continue {
                final_status,
                turn_seq,
            } if timed_out => {
                return Ok(WaitForSessionResult {
                    satisfied: false,
                    final_status,
                    blocked_reason: None,
                    waited_ms,
                    turn_seq,
                });
            }
            WaitObservation::Continue { .. } => {}
        }
    }
}

pub(super) async fn query_session_status_for_automatic_submit(
    state: &CollabCtx,
    session_id: &str,
) -> std::result::Result<Option<SessionStatus>, String> {
    let sid = session_id.to_string();
    let status = backend_call_for_state(state.terminal_backend.clone(), move |backend| {
        backend.get_session_status(&sid)
    })
    .await?;
    Ok(status.map(|status| {
        state.session_state_machine.status_for_automatic_submit(
            &status.session_id,
            status.status,
            status.last_output_at,
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn wait_timeout_uses_default_and_clamps_bounds() {
        assert_eq!(
            normalized_wait_timeout_ms(None),
            WAIT_FOR_SESSION_DEFAULT_TIMEOUT_MS
        );
        assert_eq!(
            normalized_wait_timeout_ms(Some(1)),
            WAIT_FOR_SESSION_MIN_TIMEOUT_MS
        );
        assert_eq!(
            normalized_wait_timeout_ms(Some(u64::MAX)),
            WAIT_FOR_SESSION_MAX_TIMEOUT_MS
        );
    }

    #[tokio::test]
    async fn wait_for_session_fast_path_and_missing_exited_are_immediate() {
        let state_machine = Arc::new(cc_panes_core::services::SessionStateMachine::new());
        let idle = wait_for_session_with_query(
            state_machine.clone(),
            "idle-session".to_string(),
            vec![SessionStatus::Idle],
            std::time::Duration::from_secs(1),
            || async { Ok(Some(wait_test_status("idle-session", SessionStatus::Idle))) },
        )
        .await
        .expect("idle fast path");
        assert!(idle.satisfied);
        assert_eq!(idle.final_status, SessionStatus::Idle);
        assert_eq!(idle.waited_ms, 0);

        let missing = wait_for_session_with_query(
            state_machine,
            "missing-session".to_string(),
            vec![SessionStatus::Exited],
            std::time::Duration::from_secs(1),
            || async { Ok(None) },
        )
        .await
        .expect("missing session satisfies exited");
        assert!(missing.satisfied);
        assert_eq!(missing.final_status, SessionStatus::Exited);
        assert_eq!(missing.waited_ms, 0);
    }

    #[tokio::test]
    async fn wait_for_session_second_snapshot_closes_subscribe_race() {
        let state_machine = Arc::new(cc_panes_core::services::SessionStateMachine::new());
        let status = Arc::new(Mutex::new(SessionStatus::Thinking));
        let calls = Arc::new(AtomicUsize::new(0));
        let query_state_machine = state_machine.clone();
        let query_status = status.clone();
        let query_calls = calls.clone();

        let result = wait_for_session_with_query(
            state_machine,
            "race-session".to_string(),
            vec![SessionStatus::Idle],
            std::time::Duration::from_secs(1),
            move || {
                let observed = *query_status
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if query_calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    *query_status
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = SessionStatus::Idle;
                    query_state_machine.on_event(
                        "race-session",
                        &cc_cli_adapters::CcPaneEvent::TurnEnd,
                        None,
                        &serde_json::json!({}),
                    );
                }
                async move { Ok(Some(wait_test_status("race-session", observed))) }
            },
        )
        .await
        .expect("second snapshot catches transition");

        assert!(result.satisfied);
        assert_eq!(result.final_status, SessionStatus::Idle);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn wait_for_session_wakes_on_matching_transition() {
        let state_machine = Arc::new(cc_panes_core::services::SessionStateMachine::new());
        state_machine.on_event(
            "event-session",
            &cc_cli_adapters::CcPaneEvent::PromptBefore,
            None,
            &serde_json::json!({}),
        );
        let status = Arc::new(Mutex::new(SessionStatus::Thinking));
        let calls = Arc::new(AtomicUsize::new(0));
        let query_status = status.clone();
        let query_calls = calls.clone();
        let waiter_state_machine = state_machine.clone();
        let waiter = tokio::spawn(wait_for_session_with_query(
            waiter_state_machine,
            "event-session".to_string(),
            vec![SessionStatus::Idle],
            std::time::Duration::from_secs(1),
            move || {
                query_calls.fetch_add(1, Ordering::SeqCst);
                let observed = *query_status
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                async move { Ok(Some(wait_test_status("event-session", observed))) }
            },
        ));
        while calls.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }

        *status.lock().unwrap_or_else(|error| error.into_inner()) = SessionStatus::Idle;
        state_machine.on_event(
            "event-session",
            &cc_cli_adapters::CcPaneEvent::TurnEnd,
            None,
            &serde_json::json!({}),
        );

        let result = waiter.await.expect("wait task").expect("wait result");
        assert!(result.satisfied);
        assert_eq!(result.final_status, SessionStatus::Idle);
        assert_eq!(result.turn_seq, 1);
    }

    #[tokio::test]
    async fn wait_for_session_returns_blocked_states_without_waiting() {
        for (status, reason) in [
            (SessionStatus::WaitingInput, "waiting-input"),
            (SessionStatus::Error, "error"),
        ] {
            let result = wait_for_session_with_query(
                Arc::new(cc_panes_core::services::SessionStateMachine::new()),
                "blocked-session".to_string(),
                vec![SessionStatus::Idle],
                std::time::Duration::from_secs(1),
                || async { Ok(Some(wait_test_status("blocked-session", status))) },
            )
            .await
            .expect("blocked result");
            assert!(!result.satisfied);
            assert_eq!(result.final_status, status);
            assert_eq!(result.blocked_reason.as_deref(), Some(reason));
            assert_eq!(result.waited_ms, 0);
        }
    }

    #[tokio::test]
    async fn clear_like_turn_end_does_not_satisfy_wait_for_exited() {
        let state_machine = Arc::new(cc_panes_core::services::SessionStateMachine::new());
        state_machine.on_event(
            "clear-session",
            &cc_cli_adapters::CcPaneEvent::PromptBefore,
            None,
            &serde_json::json!({}),
        );
        let status = Arc::new(Mutex::new(SessionStatus::Thinking));
        let calls = Arc::new(AtomicUsize::new(0));
        let query_status = status.clone();
        let query_calls = calls.clone();
        let waiter_state_machine = state_machine.clone();
        let waiter = tokio::spawn(wait_for_session_with_query(
            waiter_state_machine,
            "clear-session".to_string(),
            vec![SessionStatus::Exited],
            std::time::Duration::from_millis(40),
            move || {
                query_calls.fetch_add(1, Ordering::SeqCst);
                let observed = *query_status
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                async move { Ok(Some(wait_test_status("clear-session", observed))) }
            },
        ));
        while calls.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }

        // CLI hook 已过滤 reason=clear 的 SessionEnd；可能到达的 TurnEnd 只能进入 Idle。
        *status.lock().unwrap_or_else(|error| error.into_inner()) = SessionStatus::Idle;
        state_machine.on_event(
            "clear-session",
            &cc_cli_adapters::CcPaneEvent::TurnEnd,
            None,
            &serde_json::json!({ "reason": "clear" }),
        );

        let result = waiter.await.expect("wait task").expect("wait result");
        assert!(!result.satisfied);
        assert_eq!(result.final_status, SessionStatus::Idle);
        assert!(result.blocked_reason.is_none());
    }

    #[test]
    fn periodic_wait_recheck_observes_stale_busy_fallback() {
        let state_machine = cc_panes_core::services::SessionStateMachine::new();
        let session_id = "stale-session";
        state_machine.on_event(
            session_id,
            &cc_cli_adapters::CcPaneEvent::PromptBefore,
            None,
            &serde_json::json!({}),
        );
        let snapshot = state_machine.snapshot(session_id).expect("state entry");
        let query_time = snapshot.last_hook_event_at
            + std::time::Duration::from_secs(
                cc_panes_core::constants::session_state::STALE_BUSY_TIMEOUT_SECS + 1,
            );
        let effective =
            state_machine.status_for_query_at(session_id, SessionStatus::Thinking, query_time);

        let observation = observe_wait_status(
            &state_machine,
            session_id,
            &[SessionStatus::Idle],
            Some(wait_test_status(session_id, effective)),
            WAIT_FOR_SESSION_RECHECK_SECS * 1_000,
        )
        .expect("wait observation");
        let WaitObservation::Done(result) = observation else {
            panic!("stale busy fallback should satisfy idle wait");
        };
        assert!(result.satisfied);
        assert_eq!(result.final_status, SessionStatus::Idle);
    }

    #[test]
    fn session_status_json_reports_pending_approval_and_tool_fields() {
        let mut info = wait_test_status("pty-1", SessionStatus::WaitingInput);
        info.current_tool_name = Some("mcp__ccpanes__update_task_binding".to_string());
        let status = QueriedSessionStatus {
            info,
            pending_approval: Some("Allow the ccpanes MCP server to run tool \"x\"?".to_string()),
        };
        let value = session_status_json(&status);
        assert_eq!(value["status"], "waitingInput");
        assert_eq!(
            value["currentToolName"],
            "mcp__ccpanes__update_task_binding"
        );
        assert_eq!(
            value["pendingApproval"],
            "Allow the ccpanes MCP server to run tool \"x\"?"
        );
        assert!(value.get("currentToolSummary").is_none());

        let plain = QueriedSessionStatus {
            info: wait_test_status("pty-2", SessionStatus::Idle),
            pending_approval: None,
        };
        let value = session_status_json(&plain);
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["lastOutputAt", "sessionId", "status"]);
    }

    // ---- docs/121 3.2 特征测试：wait 观测搬进 core 之前锁住现状 ----

    #[test]
    fn missing_session_is_an_error_unless_waiting_for_exit() {
        let state_machine = cc_panes_core::services::SessionStateMachine::new();
        let error = observe_wait_status(&state_machine, "ghost", &[SessionStatus::Idle], None, 7)
            .err()
            .expect("missing session must error");
        assert_eq!(error, "会话 'ghost' 不存在");

        let WaitObservation::Done(result) = observe_wait_status(
            &state_machine,
            "ghost",
            &[SessionStatus::Idle, SessionStatus::Exited],
            None,
            7,
        )
        .expect("exit wait") else {
            panic!("missing session satisfies an exit wait");
        };
        assert_eq!(
            result,
            WaitForSessionResult {
                satisfied: true,
                final_status: SessionStatus::Exited,
                blocked_reason: None,
                waited_ms: 7,
                turn_seq: 0,
            }
        );
    }

    #[test]
    fn explicitly_awaited_blocking_status_is_satisfied_not_blocked() {
        let state_machine = cc_panes_core::services::SessionStateMachine::new();
        for status in [SessionStatus::WaitingInput, SessionStatus::Error] {
            let WaitObservation::Done(result) = observe_wait_status(
                &state_machine,
                "s",
                &[status],
                Some(wait_test_status("s", status)),
                3,
            )
            .expect("observation") else {
                panic!("awaited status must finish the wait");
            };
            assert!(result.satisfied, "{status:?}");
            assert_eq!(result.blocked_reason, None);
            assert_eq!(result.final_status, status);
        }
    }

    #[test]
    fn non_matching_live_status_continues_with_snapshot_turn_seq() {
        let state_machine = cc_panes_core::services::SessionStateMachine::new();
        for event in [
            cc_cli_adapters::CcPaneEvent::PromptBefore,
            cc_cli_adapters::CcPaneEvent::TurnEnd,
            cc_cli_adapters::CcPaneEvent::PromptBefore,
            cc_cli_adapters::CcPaneEvent::TurnEnd,
            cc_cli_adapters::CcPaneEvent::PromptBefore,
        ] {
            state_machine.on_event("busy", &event, None, &serde_json::json!({}));
        }
        for status in [
            SessionStatus::Thinking,
            SessionStatus::ToolRunning,
            SessionStatus::Compacting,
            SessionStatus::Active,
            SessionStatus::Initializing,
            SessionStatus::Exited,
        ] {
            match observe_wait_status(
                &state_machine,
                "busy",
                &[SessionStatus::Idle],
                Some(wait_test_status("busy", status)),
                11,
            )
            .expect("observation")
            {
                WaitObservation::Continue {
                    final_status,
                    turn_seq,
                } => {
                    assert_eq!(final_status, status);
                    assert_eq!(turn_seq, 2);
                }
                WaitObservation::Done(result) => {
                    panic!("{status:?} must not finish an idle wait: {result:?}")
                }
            }
        }
    }

    #[test]
    fn wait_result_json_shape_is_camel_case_and_omits_missing_blocked_reason() {
        let plain = serde_json::to_value(WaitForSessionResult {
            satisfied: false,
            final_status: SessionStatus::Thinking,
            blocked_reason: None,
            waited_ms: 15,
            turn_seq: 3,
        })
        .unwrap();
        assert_eq!(
            plain,
            serde_json::json!({
                "satisfied": false,
                "finalStatus": "thinking",
                "waitedMs": 15,
                "turnSeq": 3,
            })
        );
        let blocked = serde_json::to_value(WaitForSessionResult {
            satisfied: false,
            final_status: SessionStatus::WaitingInput,
            blocked_reason: Some("waiting-input".to_string()),
            waited_ms: 0,
            turn_seq: 0,
        })
        .unwrap();
        assert_eq!(blocked["blockedReason"], "waiting-input");
        assert_eq!(blocked["finalStatus"], "waitingInput");
    }

    #[tokio::test]
    async fn wait_for_session_propagates_query_errors() {
        let result = wait_for_session_with_query(
            Arc::new(cc_panes_core::services::SessionStateMachine::new()),
            "s".to_string(),
            vec![SessionStatus::Idle],
            std::time::Duration::from_secs(1),
            || async { Err("backend down".to_string()) },
        )
        .await;
        assert_eq!(result, Err("backend down".to_string()));
    }

    #[tokio::test]
    async fn transitions_of_other_sessions_do_not_requery() {
        let state_machine = Arc::new(cc_panes_core::services::SessionStateMachine::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let query_calls = calls.clone();
        let waiter = tokio::spawn(wait_for_session_with_query(
            state_machine.clone(),
            "mine".to_string(),
            vec![SessionStatus::Idle],
            std::time::Duration::from_millis(200),
            move || {
                query_calls.fetch_add(1, Ordering::SeqCst);
                async { Ok(Some(wait_test_status("mine", SessionStatus::Thinking))) }
            },
        ));
        while calls.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
        for _ in 0..3 {
            state_machine.on_event(
                "someone-else",
                &cc_cli_adapters::CcPaneEvent::PromptBefore,
                None,
                &serde_json::json!({}),
            );
            state_machine.on_event(
                "someone-else",
                &cc_cli_adapters::CcPaneEvent::TurnEnd,
                None,
                &serde_json::json!({}),
            );
        }
        let result = waiter.await.expect("wait task").expect("wait result");
        assert!(!result.satisfied);
        assert_eq!(result.final_status, SessionStatus::Thinking);
        assert!(result.blocked_reason.is_none());
        assert!(result.waited_ms >= 200);
        // 两次快照 + 超时时一次；别的会话的跃迁不触发重查。
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }
}
