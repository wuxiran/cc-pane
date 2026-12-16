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
#[path = "wait_tests.rs"]
mod tests;
