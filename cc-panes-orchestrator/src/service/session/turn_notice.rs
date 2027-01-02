//! 一轮结束的「完成」通知，桌面与 daemon 两个宿主共用。
//!
//! 有 hook 的 CLI 把回复原文带在跃迁里，直接发。靠终端状态（OSC 7501）得知结束的 CLI（Codex）
//! 没带内容，先从会话记录读这一轮的问答：补记「最后提示」，再带着回复发通知。
use super::*;
use cc_cli_adapters::HookInfo;
use cc_panes_core::services::agent_transcript::native_transcript_file;
use cc_panes_core::services::workbench::digest::last_turn_exchange;
use cc_panes_core::services::StateTransition;

pub fn notify_turn_end(state: &AppState, transition: &StateTransition) {
    if transition.interrupted {
        return;
    }
    let source = match transition.last_message {
        Some(_) => None,
        None => transcript_source(state, &transition.pty_session_id),
    };
    let Some((cli_tool, resume_id)) = source else {
        send(state, transition, transition.last_message.as_deref());
        return;
    };
    // 跃迁回调跑在 PTY 读线程上，找文件、读文件放到独立线程。
    let (task_state, task_transition) = (state.clone(), transition.clone());
    let spawned = std::thread::Builder::new()
        .name("turn-notice".to_string())
        .spawn(move || {
            let turn = read_turn(&cli_tool, &resume_id);
            rest_hooks::record_live_prompt(&task_state, &task_transition.pty_session_id, &turn);
            send(&task_state, &task_transition, turn.last_reply.as_deref());
        });
    if let Err(error) = spawned {
        warn!(%error, "turn notice thread spawn failed");
        send(state, transition, None);
    }
}

fn send(state: &AppState, transition: &StateTransition, reply: Option<&str>) {
    state
        .notifier
        .turn_end(&transition.pty_session_id, transition.turn_seq, reply, None);
}

/// 自报终端状态、且已知会话记录 id 的会话。
pub(crate) fn transcript_source(state: &AppState, session_id: &str) -> Option<(String, String)> {
    let record = state
        .launch_history_service
        .find_by_pty_session_id(session_id)
        .unwrap_or_else(|error| {
            debug!(session_id, %error, "turn notice: read launch record failed");
            None
        })?;
    state
        .local_terminal_service
        .cli_registry()
        .get(&record.cli_tool)?
        .terminal_state()?;
    Some((record.cli_tool, record.resume_session_id?))
}

pub(crate) fn read_turn(cli_tool: &str, resume_id: &str) -> HookInfo {
    let Some(path) = native_transcript_file(cli_tool, resume_id) else {
        return HookInfo::default();
    };
    let (prompt, last_reply) = last_turn_exchange(cli_tool, &path);
    HookInfo {
        prompt,
        last_reply,
        ..HookInfo::default()
    }
}
