//! `GET /api/sessions/{id}/conversation`：终端会话的只读对话记录（移动端对话视图）。
//!
//! 增量走轻量轮询：客户端带 `since=<revision>&after=<最后一条消息 id>`，记录文件
//! 没变时只回状态（不解析文件）。不新增跨 daemon 事件——数据全在本进程可读的
//! `launch_history` 与 CLI 自己的 JSONL 里，状态/末尾输出经 `terminal_backend` 读。

use axum::{
    extract::{Path, Query, State},
    Json,
};
use cc_panes_core::models::SessionConversation;
use cc_panes_core::services::session_conversation::{
    parse_pending_prompt, read_session_conversation, ConversationQuery,
};
use cc_panes_core::services::terminal_service::SessionStatus;

use crate::state::AppState;

/// 解析待确认提示时读取的终端末尾行数。
const PROMPT_TAIL_LINES: usize = 40;

pub async fn get_session_conversation(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<ConversationQuery>,
) -> Json<SessionConversation> {
    let result = tokio::task::spawn_blocking(move || build_conversation(&state, &id, &query)).await;
    Json(result.unwrap_or_else(|_| {
        // panic payload 可能含对话正文，日志不带内容。
        tracing::error!("session conversation reader failed");
        SessionConversation::default()
    }))
}

fn build_conversation(
    state: &AppState,
    session_id: &str,
    query: &ConversationQuery,
) -> SessionConversation {
    let record = state
        .launch_history_service
        .find_by_pty_session_id(session_id)
        .unwrap_or_else(|error| {
            tracing::warn!(session_id, error = %error, "conversation launch lookup failed");
            None
        });
    let conversation = read_session_conversation(session_id, record.as_ref(), query);
    let status = state
        .terminal_backend
        .get_session_status(session_id)
        .ok()
        .flatten()
        .map(|info| info.status);
    attach_live_state(conversation, status, || {
        state
            .terminal_backend
            .get_session_output(session_id, PROMPT_TAIL_LINES)
            .map(|output| output.lines)
            .unwrap_or_default()
    })
}

/// 补齐会话状态；只有 waitingInput 才去读终端末尾解析提示。
fn attach_live_state(
    mut conversation: SessionConversation,
    status: Option<SessionStatus>,
    tail_lines: impl FnOnce() -> Vec<String>,
) -> SessionConversation {
    conversation.status = status.and_then(|status| {
        serde_json::to_value(status)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
    });
    if status == Some(SessionStatus::WaitingInput) {
        conversation.pending_prompt = Some(parse_pending_prompt(&tail_lines()));
    }
    conversation
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_input_attaches_prompt_and_other_states_do_not_read_output() {
        let waiting = attach_live_state(
            SessionConversation::default(),
            Some(SessionStatus::WaitingInput),
            || vec!["Allow?".into(), "› 1. Yes".into(), "  2. No (esc)".into()],
        );
        assert_eq!(waiting.status.as_deref(), Some("waitingInput"));
        let prompt = waiting.pending_prompt.expect("prompt");
        assert_eq!(prompt.text, "Allow?");
        assert_eq!(prompt.options.len(), 2);

        let busy = attach_live_state(
            SessionConversation::default(),
            Some(SessionStatus::ToolRunning),
            || panic!("must not read output"),
        );
        assert_eq!(busy.status.as_deref(), Some("toolRunning"));
        assert!(busy.pending_prompt.is_none());

        let json = serde_json::to_value(attach_live_state(
            SessionConversation::default(),
            None,
            Vec::new,
        ))
        .unwrap();
        assert!(json.get("status").is_none());
        assert_eq!(json["supported"], false);
    }
}
