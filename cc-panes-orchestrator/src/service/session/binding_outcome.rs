//! 顶层任务绑定跟随会话推进（桌面与 daemon 两个宿主共用）。
//!
//! 没有 parent 的顶层任务没有 leader 来收口，绑定会一直停在 running。这里把会话状态机的
//! 结构化跃迁（hook / OSC）映射成一轮的结果交给 `TaskBindingService::record_turn_outcome`，
//! 并提供启动 / 查询时的对账。规则见 `cc-panes-core` 的 `task_binding_turn_outcome.rs`。
use super::*;
use cc_panes_core::services::{
    terminal_service::SessionStatus, LiveSessionState, StateTransition, TurnOutcome,
};
use std::collections::HashMap;

/// 跃迁 → 一轮的结果；`None` = 与顶层任务无关的跃迁。
pub fn outcome_for(transition: &StateTransition) -> Option<TurnOutcome> {
    if transition.from == transition.to {
        return None;
    }
    match transition.to {
        // 手动压缩完回到空闲（也标了 interrupted）不是一轮的结果。
        SessionStatus::Idle if transition.from == SessionStatus::Compacting => None,
        SessionStatus::Idle if transition.interrupted => transition
            .from
            .is_busy()
            .then_some(TurnOutcome::Interrupted),
        SessionStatus::Idle => transition.from.is_busy().then(|| TurnOutcome::Ended {
            summary: transition.last_message.clone(),
        }),
        SessionStatus::Error => Some(TurnOutcome::Failed),
        SessionStatus::Thinking | SessionStatus::ToolRunning => Some(TurnOutcome::Resumed),
        _ => None,
    }
}

/// 状态机 listener 调用：跃迁回调跑在 hook / PTY 读线程上，查库、读转录放到独立线程。
pub fn record_transition(state: &AppState, transition: &StateTransition) {
    let Some(outcome) = outcome_for(transition) else {
        return;
    };
    let bindings = state.task_binding_service.clone();
    let session_id = transition.pty_session_id.clone();
    // 没带回复的 CLI（Codex 经 OSC 得知结束）：从会话记录读这一轮的回复当摘要，
    // 否则之后关掉会话会因「完成却没有摘要」被判失败。
    let source = match &outcome {
        TurnOutcome::Ended { summary: None } => turn_notice::transcript_source(state, &session_id),
        _ => None,
    };
    let spawned = std::thread::Builder::new()
        .name("binding-outcome".to_string())
        .spawn(move || {
            let outcome = match (outcome, source) {
                (TurnOutcome::Ended { summary: None }, Some((cli_tool, resume_id))) => {
                    TurnOutcome::Ended {
                        summary: turn_notice::read_turn(&cli_tool, &resume_id).last_reply,
                    }
                }
                (outcome, _) => outcome,
            };
            if let Err(error) = bindings.record_turn_outcome(&session_id, outcome) {
                warn!(%error, session_id, "[binding-outcome] record turn outcome failed");
            }
        });
    if let Err(error) = spawned {
        warn!(%error, "[binding-outcome] thread spawn failed");
    }
}

/// 会话现状 → 对账口径。
pub fn live_state(status: SessionStatus) -> LiveSessionState {
    match status {
        SessionStatus::Idle => LiveSessionState::Idle,
        SessionStatus::Error => LiveSessionState::Error,
        _ => LiveSessionState::Other,
    }
}

/// 对账还标着 running 的顶层任务（启动时、查询任务列表时）。拿不到后端会话列表时不动，
/// 免得把活任务误判成「会话已不在」。
pub async fn reconcile_top_level_tasks(state: &AppState) -> usize {
    let statuses = match backend_call(state, |backend| backend.get_all_status()).await {
        Ok(statuses) => statuses,
        Err(error) => {
            debug!(%error, "[binding-outcome] live sessions unavailable, skip reconcile");
            return 0;
        }
    };
    let live: HashMap<String, LiveSessionState> = statuses
        .into_iter()
        .map(|info| (info.session_id, live_state(info.status)))
        .collect();
    let bindings = state.task_binding_service.clone();
    match tokio::task::spawn_blocking(move || {
        bindings.reconcile_top_level_tasks(&live, chrono::Utc::now())
    })
    .await
    {
        Ok(Ok(changed)) => {
            if changed > 0 {
                info!(
                    changed,
                    "[binding-outcome] reconciled stale top-level tasks"
                );
            }
            changed
        }
        Ok(Err(error)) => {
            warn!(%error, "[binding-outcome] reconcile failed");
            0
        }
        Err(error) => {
            warn!(%error, "[binding-outcome] reconcile task panicked");
            0
        }
    }
}

#[cfg(test)]
#[path = "binding_outcome_tests.rs"]
mod tests;
