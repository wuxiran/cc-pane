//! wait_for_session 的观测与等待循环：超时归一、单次观测判定、
//! 「快照 → 订阅 → 再快照 → 跃迁 / 定时重查 / 超时」循环。会话状态查询由调用方注入。
use std::future::Future;
use std::sync::Arc;

use serde::Serialize;

use crate::services::terminal_service::{SessionStatus, SessionStatusInfo};

pub const WAIT_FOR_SESSION_DEFAULT_TIMEOUT_MS: u64 = 180_000;
pub const WAIT_FOR_SESSION_MIN_TIMEOUT_MS: u64 = 1_000;
pub const WAIT_FOR_SESSION_MAX_TIMEOUT_MS: u64 = 570_000;
pub const WAIT_FOR_SESSION_RECHECK_SECS: u64 = 15;

pub fn normalized_wait_timeout_ms(timeout_ms: Option<u64>) -> u64 {
    timeout_ms
        .unwrap_or(WAIT_FOR_SESSION_DEFAULT_TIMEOUT_MS)
        .clamp(
            WAIT_FOR_SESSION_MIN_TIMEOUT_MS,
            WAIT_FOR_SESSION_MAX_TIMEOUT_MS,
        )
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WaitForSessionResult {
    pub satisfied: bool,
    pub final_status: SessionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    pub waited_ms: u64,
    pub turn_seq: u64,
}

pub enum WaitObservation {
    Done(WaitForSessionResult),
    Continue {
        final_status: SessionStatus,
        turn_seq: u64,
    },
}

pub fn observe_wait_status(
    state_machine: &crate::services::SessionStateMachine,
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

pub async fn wait_for_session_with_query<F, Fut>(
    state_machine: Arc<crate::services::SessionStateMachine>,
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
                    crate::services::StateTransition,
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

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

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

    /// wait_for_session 的参数说明写着「默认 180000，最大 570000」（工具目录 golden 只锁文字，
    /// 不锁夹取值）；570s 低于 MCP 客户端常见的 600s 请求超时。改这几个数要同步改工具说明。
    #[test]
    fn wait_timeout_bounds_match_the_documented_tool_contract() {
        assert_eq!(normalized_wait_timeout_ms(None), 180_000);
        assert_eq!(normalized_wait_timeout_ms(Some(999)), 1_000);
        assert_eq!(normalized_wait_timeout_ms(Some(1_000)), 1_000);
        assert_eq!(normalized_wait_timeout_ms(Some(42_000)), 42_000);
        assert_eq!(normalized_wait_timeout_ms(Some(570_000)), 570_000);
        assert_eq!(normalized_wait_timeout_ms(Some(570_001)), 570_000);
        assert_eq!(WAIT_FOR_SESSION_RECHECK_SECS, 15);
    }

    #[tokio::test]
    async fn wait_for_session_fast_path_and_missing_exited_are_immediate() {
        let state_machine = Arc::new(crate::services::SessionStateMachine::new());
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
        let state_machine = Arc::new(crate::services::SessionStateMachine::new());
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
        let state_machine = Arc::new(crate::services::SessionStateMachine::new());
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

    /// 受控时钟下的跃迁唤醒：截止 600 s、定时重查 15 s，外层独立超时 5 s。
    /// 只有循环里的跃迁分支能在 5 s 内把它叫醒（超时与重查都更晚）。
    #[tokio::test(start_paused = true)]
    async fn matching_transition_wakes_the_loop_before_recheck_or_deadline() {
        let state_machine = Arc::new(crate::services::SessionStateMachine::new());
        state_machine.on_event(
            "edge-session",
            &cc_cli_adapters::CcPaneEvent::PromptBefore,
            None,
            &serde_json::json!({}),
        );
        let status = Arc::new(Mutex::new(SessionStatus::Thinking));
        let calls = Arc::new(AtomicUsize::new(0));
        let query_status = status.clone();
        let query_calls = calls.clone();
        let waiter = tokio::spawn(wait_for_session_with_query(
            state_machine.clone(),
            "edge-session".to_string(),
            vec![SessionStatus::Idle],
            std::time::Duration::from_secs(600),
            move || {
                query_calls.fetch_add(1, Ordering::SeqCst);
                let observed = *query_status
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                async move { Ok(Some(wait_test_status("edge-session", observed))) }
            },
        ));
        while calls.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
        let started = tokio::time::Instant::now();

        *status.lock().unwrap_or_else(|error| error.into_inner()) = SessionStatus::Idle;
        state_machine.on_event(
            "edge-session",
            &cc_cli_adapters::CcPaneEvent::TurnEnd,
            None,
            &serde_json::json!({}),
        );

        let result = tokio::time::timeout(std::time::Duration::from_secs(5), waiter)
            .await
            .expect("the matching transition must wake the waiter within 5 s")
            .expect("wait task")
            .expect("wait result");
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert!(result.satisfied);
        assert_eq!(result.final_status, SessionStatus::Idle);
        assert_eq!(result.turn_seq, 1);
        // 两次快照 + 跃迁唤醒后一次。
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    /// 受控时钟下的定时重查唤醒：没有任何跃迁，状态悄悄变成 Idle；截止 600 s，
    /// 外层独立超时 20 s。只有 15 s 一次的重查分支能在 20 s 内把它叫醒。
    #[tokio::test(start_paused = true)]
    async fn periodic_recheck_wakes_the_loop_without_any_transition() {
        let state_machine = Arc::new(crate::services::SessionStateMachine::new());
        let status = Arc::new(Mutex::new(SessionStatus::Thinking));
        let calls = Arc::new(AtomicUsize::new(0));
        let query_status = status.clone();
        let query_calls = calls.clone();
        let started = tokio::time::Instant::now();
        let waiter = tokio::spawn(wait_for_session_with_query(
            state_machine,
            "quiet-session".to_string(),
            vec![SessionStatus::Idle],
            std::time::Duration::from_secs(600),
            move || {
                query_calls.fetch_add(1, Ordering::SeqCst);
                let observed = *query_status
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                async move { Ok(Some(wait_test_status("quiet-session", observed))) }
            },
        ));
        while calls.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
        *status.lock().unwrap_or_else(|error| error.into_inner()) = SessionStatus::Idle;

        let result = tokio::time::timeout(std::time::Duration::from_secs(20), waiter)
            .await
            .expect("the periodic recheck must wake the waiter within 20 s")
            .expect("wait task")
            .expect("wait result");
        let elapsed = started.elapsed();
        assert!(
            elapsed >= std::time::Duration::from_secs(WAIT_FOR_SESSION_RECHECK_SECS),
            "{elapsed:?}"
        );
        assert!(elapsed < std::time::Duration::from_secs(20), "{elapsed:?}");
        assert!(result.satisfied);
        assert_eq!(result.final_status, SessionStatus::Idle);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn wait_for_session_returns_blocked_states_without_waiting() {
        for (status, reason) in [
            (SessionStatus::WaitingInput, "waiting-input"),
            (SessionStatus::Error, "error"),
        ] {
            let result = wait_for_session_with_query(
                Arc::new(crate::services::SessionStateMachine::new()),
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
        let state_machine = Arc::new(crate::services::SessionStateMachine::new());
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
        let state_machine = crate::services::SessionStateMachine::new();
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
                crate::constants::session_state::STALE_BUSY_TIMEOUT_SECS + 1,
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
    fn missing_session_is_an_error_unless_waiting_for_exit() {
        let state_machine = crate::services::SessionStateMachine::new();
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
        let state_machine = crate::services::SessionStateMachine::new();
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
        let state_machine = crate::services::SessionStateMachine::new();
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
            Arc::new(crate::services::SessionStateMachine::new()),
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
        let state_machine = Arc::new(crate::services::SessionStateMachine::new());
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
