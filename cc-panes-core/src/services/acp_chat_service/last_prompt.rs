//! 对话里用户最后说的一句话（`GET /acp/chats` 的 `lastPrompt`，手机列表的副标题）。
//!
//! 跟着事件走，不读转写文件：
//! - `user_prompt`：刚发出的一句；
//! - `history_replay` 期间的 `user_message_chunk`：重新打开的对话由 agent 回放的历史；
//! - `transcript_restore`：agent 不回放时用本地转写补的旧消息。
//!
//! 正文不进日志。
use serde_json::Value;

use super::event_log::USER_PROMPT_KIND;
use super::handoff::is_handoff_context;
use crate::services::agent_transcript::prompt_origin::is_injected_prompt;
use crate::services::cli_sessions::last_prompt::{is_app_message, truncate_prompt};

/// 原生 Codex 回放历史时给附件合成的文字（`native/protocol.rs::history_user_updates`）。
const ATTACHMENT_PLACEHOLDERS: &[&str] = &[
    "[Image reference:",
    "[Local image reference:",
    "[History input:",
];

#[derive(Debug, Default)]
pub(super) struct LastPrompt {
    text: Option<String>,
    replay: Option<Replay>,
}

/// 回放是一个事务：`commit` 才算数，`abort` 丢弃。
#[derive(Debug, Default)]
struct Replay {
    text: Option<String>,
    /// 正在拼的那条用户消息（一条消息可能分几块送来）。
    message: String,
}

impl Replay {
    fn finish_message(&mut self) {
        if let Some(text) = user_text(&std::mem::take(&mut self.message)) {
            self.text = Some(text);
        }
    }

    fn observe(&mut self, update: &Value) {
        if update["sessionUpdate"] != "user_message_chunk" {
            self.finish_message();
            return;
        }
        let Some(chunk) = update["content"]["text"].as_str() else {
            return;
        };
        if ATTACHMENT_PLACEHOLDERS
            .iter()
            .any(|prefix| chunk.starts_with(prefix))
        {
            return;
        }
        if is_not_from_user(chunk) {
            self.finish_message();
        } else {
            self.message.push_str(chunk);
        }
    }
}

impl LastPrompt {
    pub(super) fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    pub(super) fn observe(&mut self, kind: &str, payload: &Value) {
        match kind {
            USER_PROMPT_KIND => {
                if let Some(text) = prompt_text(payload) {
                    self.text = Some(text);
                }
            }
            "history_replay" => match payload["phase"].as_str() {
                Some("begin") => self.replay = Some(Replay::default()),
                Some("commit") => {
                    if let Some(mut replay) = self.replay.take() {
                        replay.finish_message();
                        self.text = replay.text.or_else(|| self.text.take());
                    }
                }
                _ => self.replay = None,
            },
            "update" => {
                if let Some(replay) = &mut self.replay {
                    replay.observe(&payload["update"]);
                }
            }
            // 比回放更早的内容，只在没有更新的一句时用。
            "transcript_restore" if self.text.is_none() => self.text = restored_text(payload),
            _ => {}
        }
    }
}

/// 别人经 IM / 其他 Bot / 其他对话发来的不算用户在这里说的。
fn prompt_text(payload: &Value) -> Option<String> {
    let origin = payload["origin"].as_str().unwrap_or_default();
    if matches!(origin, "im" | "chat") || origin.starts_with("bot:") {
        return None;
    }
    payload["blocks"]
        .as_array()?
        .iter()
        .filter(|block| block["type"] == "text")
        .find_map(|block| user_text(block["text"].as_str()?))
}

fn restored_text(payload: &Value) -> Option<String> {
    payload["items"]
        .as_array()?
        .iter()
        .rev()
        .filter(|item| item["type"] == "user")
        .find_map(|item| user_text(item["text"].as_str()?))
}

fn is_not_from_user(text: &str) -> bool {
    is_injected_prompt(text)
        || is_handoff_context(text)
        || is_app_message(text)
        || text.trim_start().starts_with("[Request interrupted")
}

fn user_text(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && !is_not_from_user(text)).then(|| truncate_prompt(text))
}

#[cfg(test)]
#[path = "last_prompt_tests.rs"]
mod tests;
