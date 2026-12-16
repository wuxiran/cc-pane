//! 会话「最近一次问答」：`lastPrompt`（用户最后说的话）与 `lastReply`（AI 最后的回复）。
//!
//! list_sessions / get_session_status / wait_for_session 与 REST `/api/sessions*` 共用这一处，
//! 调用方不必再去读终端输出猜「做到哪里了」。拿不到的字段省略。
//! - `lastPrompt`：launch_history，只记人说的（见 `PromptOriginProbe`）。
//! - `lastReply`：上一轮结束时 hook 带来的原文（adapter 的 `hook_turn_info`）；新一轮进行中、应用重启后或 CLI 没带时
//!   读转录末尾，所以忙碌时它可能是这一轮的中途进展。
use super::*;
use cc_panes_core::services::agent_transcript::native_transcript_file;
use cc_panes_core::services::workbench::digest::{
    last_assistant_message, plain_preview, truncate_chars,
};

/// 列表里每条的预览长度 / 单会话查询的长度（字符）。
pub const EXCHANGE_LIST_CHARS: usize = 200;
pub const EXCHANGE_DETAIL_CHARS: usize = 2000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionExchange {
    pub last_prompt: Option<String>,
    pub last_reply: Option<String>,
}

impl SessionExchange {
    pub fn attach(&self, value: &mut serde_json::Value) {
        for (key, field) in [
            ("lastPrompt", &self.last_prompt),
            ("lastReply", &self.last_reply),
        ] {
            if let Some(field) = field {
                value[key] = serde_json::Value::String(field.clone());
            }
        }
    }
}

fn load_exchange(state: &AppState, session_id: &str, max_chars: usize) -> SessionExchange {
    let record = state
        .launch_history_service
        .find_by_pty_session_id(session_id)
        .unwrap_or_else(|error| {
            debug!(session_id, %error, "session exchange: read launch record failed");
            None
        });
    let last_reply = state
        .session_state_machine
        .snapshot(session_id)
        .and_then(|entry| entry.last_message)
        .or_else(|| {
            let workbench = state.late_services.workbench.get()?;
            workbench.transcript_last_reply(session_id)
        })
        // 没有 TurnEnd hook 的 CLI（Codex）：按 resume id 找转录。
        .or_else(|| {
            let record = record.as_ref()?;
            let resume_id = record.resume_session_id.as_deref()?;
            let path = native_transcript_file(&record.cli_tool, resume_id)?;
            last_assistant_message(&record.cli_tool, &path)
        });
    let last_prompt = record.and_then(|record| record.last_prompt);
    SessionExchange {
        last_prompt: last_prompt
            .filter(|text| !text.trim().is_empty())
            .map(|text| truncate_chars(&text, max_chars)),
        last_reply: last_reply.and_then(|text| plain_preview(&text, max_chars)),
    }
}

/// 批量读取，顺序与入参一致。要读库和转录文件，放到阻塞线程。
pub async fn session_exchanges(
    state: &AppState,
    session_ids: Vec<String>,
    max_chars: usize,
) -> Vec<SessionExchange> {
    let count = session_ids.len();
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        session_ids
            .iter()
            .map(|id| load_exchange(&state, id, max_chars))
            .collect()
    })
    .await
    .unwrap_or_else(|error| {
        warn!(%error, "session exchange: read task failed");
        vec![SessionExchange::default(); count]
    })
}

/// 给单个会话的 JSON 补上问答。
pub async fn attach_session_exchange(
    state: &AppState,
    session_id: &str,
    value: &mut serde_json::Value,
) {
    for exchange in
        session_exchanges(state, vec![session_id.to_string()], EXCHANGE_DETAIL_CHARS).await
    {
        exchange.attach(value);
    }
}
