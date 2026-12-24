use super::*;
use cc_cli_adapters::HookInfo;

/// 提交了一条 prompt：只有人说的才记（侧栏「最后提示」、气泡、通知卡「你的输入」、工作台轮次）。
///
/// 后台任务通知等也会触发这个 hook，载荷里没有来源，要等 hook 返回后转录落盘才知道
/// （见 `PromptOriginProbe`），所以放到响应之后核对，通常晚 50–160ms。没有线索可核对时当场记。
pub(super) fn note_submitted_prompt(
    state: &AppState,
    pty_session_id: &str,
    turn: &HookInfo,
    payload: &serde_json::Value,
    received_at: chrono::DateTime<chrono::Utc>,
) {
    use crate::session_prompt::{hook_prompt_is_injected, PromptOriginProbe};
    let record = move |state: &AppState,
                       pty_session_id: &str,
                       turn: &HookInfo,
                       payload: &serde_json::Value| {
        record_live_prompt(state, pty_session_id, turn);
        feed_workbench(
            state,
            pty_session_id,
            &cc_cli_adapters::CcPaneEvent::PromptBefore,
            turn,
            payload,
            received_at,
        );
    };
    if hook_prompt_is_injected(turn) {
        return;
    }
    let Some(probe) = PromptOriginProbe::from_hook_turn(turn) else {
        record(state, pty_session_id, turn, payload);
        return;
    };
    let (state, pty_session_id) = (state.clone(), pty_session_id.to_string());
    let (turn, payload) = (turn.clone(), payload.clone());
    tokio::spawn(async move {
        if probe.is_human().await {
            record(&state, &pty_session_id, &turn, &payload);
        } else {
            debug!(%pty_session_id, "hook_event: prompt was not written by the user, skipped");
        }
    });
}

/// 工作台输入：hook 是唯一可信来源（不读终端文本）。失败只记日志，不影响 hook 主链路。
pub(super) fn feed_workbench(
    state: &AppState,
    pty_session_id: &str,
    event: &cc_cli_adapters::CcPaneEvent,
    turn: &HookInfo,
    payload: &serde_json::Value,
    received_at: chrono::DateTime<chrono::Utc>,
) {
    use cc_cli_adapters::CcPaneEvent;
    let Some(workbench) = state.late_services.workbench.get() else {
        return;
    };
    let result = match event {
        CcPaneEvent::PromptBefore => {
            let prompt = crate::session_prompt::prompt_from_hook_turn(turn);
            workbench
                .note_prompt_at(pty_session_id, prompt.as_deref(), received_at)
                .map(|_| ())
        }
        CcPaneEvent::SessionInit
            if payload.get("source").and_then(serde_json::Value::as_str) == Some("clear") =>
        {
            workbench.note_session_cleared(pty_session_id).map(|_| ())
        }
        _ => Ok(()),
    };
    if let Err(error) = result {
        warn!(%error, pty_session_id, "[workbench] hook feed failed");
    }
    let tracks_transcript = matches!(
        event,
        CcPaneEvent::PromptBefore | CcPaneEvent::TurnEnd | CcPaneEvent::WaitingInput
    );
    if tracks_transcript {
        if let Some(path) = turn.transcript_path.as_deref() {
            if let Err(error) = workbench.note_transcript_path(pty_session_id, path) {
                warn!(%error, pty_session_id, "[workbench] transcript path update failed");
            }
        }
    }
}

/// 用户刚提交的输入：落库（侧栏「最后提示」）并实时推给布局条气泡。
pub(crate) fn record_live_prompt(state: &AppState, pty_session_id: &str, turn: &HookInfo) {
    let Some(prompt) = crate::session_prompt::prompt_from_hook_turn(turn) else {
        return;
    };
    if let Err(error) = state
        .launch_history_service
        .update_last_prompt_by_pty_session_id(pty_session_id, &prompt)
    {
        debug!(%pty_session_id, %error, "hook_event: persist last prompt failed");
    }
    emit_last_prompt(state.ui.as_ref(), pty_session_id, &prompt);
}

pub fn emit_last_prompt(ui: &dyn ports::OrchestratorUi, pty_session_id: &str, prompt: &str) {
    if ui.emits_allowed() {
        let _ = ui.emit(
            events::SESSION_LAST_PROMPT,
            &serde_json::json!({ "ptySessionId": pty_session_id, "prompt": prompt }),
        );
    }
}
