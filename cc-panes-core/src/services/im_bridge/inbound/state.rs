//! 渠道状态（offset + 当前 Bot + 已收下还没处理的消息），落盘以便重启后不重放。
//!
//! 语义是「至多一次」：每条 update 在处理**之前**就把 offset 推进并落盘，
//! 中途退出不会重放（不会重复执行 prompt、重复开新话题）。已排队还没交给
//! Bot 的消息记在 `pending` 里；下次启动不再执行（可能已经过时），只告诉
//! 用户哪几条被丢下了。交给 Bot 时，消息正文换成单个未完成标记；
//! 未确认送达最终回复就退出的回合，恢复时只报告结果不确定。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PendingMessage {
    pub(super) update_id: i64,
    /// 已通过发送者校验的来源。旧记录没有此字段，不能推断为当前配置的收件人。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) chat_id: Option<i64>,
    pub(super) text: String,
}

/// 同一渠道只有一个串行 worker。不要在标记中存 prompt、回复或审批内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UnfinishedTurn {
    pub(super) update_id: i64,
    pub(super) chat_id: i64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ChannelState {
    #[serde(default)]
    pub(super) offset: Option<i64>,
    #[serde(default)]
    pub(super) current_bot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) pending: Vec<PendingMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) unfinished: Option<UnfinishedTurn>,
}

impl ChannelState {
    /// 先原子出账并记下回合，再允许调用 Bot。落盘失败不提交。
    pub(super) fn start_turn(
        &mut self,
        path: &Path,
        message: &PendingMessage,
        chat_id: i64,
    ) -> bool {
        if message.chat_id != Some(chat_id)
            || self.unfinished.is_some()
            || !self.pending.contains(message)
        {
            return false;
        }
        let mut next = self.clone();
        next.pending.retain(|item| item != message);
        next.unfinished = Some(UnfinishedTurn {
            update_id: message.update_id,
            chat_id,
        });
        if !save_state(path, &next) {
            return false;
        }
        *self = next;
        true
    }

    /// 启动时丢弃全部旧队列。先持久化清理，再按当前收件人决定是否发送预览。
    pub(super) fn take_pending(&mut self, path: &Path) -> Option<Vec<PendingMessage>> {
        let pending = std::mem::take(&mut self.pending);
        if !pending.is_empty() && !save_state(path, self) {
            self.pending = pending;
            return None;
        }
        Some(pending)
    }

    /// 推进 offset（只进不退）。
    pub(super) fn advance(&mut self, update_id: i64) {
        self.offset = Some(self.offset.unwrap_or(0).max(update_id + 1));
    }
}

pub(super) fn state_path(dir: &Path, channel_id: &str) -> PathBuf {
    let safe: String = channel_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    dir.join(format!("telegram-{safe}.json"))
}

pub(super) fn load_state(path: &Path) -> ChannelState {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// 先写临时文件再改名，崩溃时不会留下半截 JSON（那会让 offset 丢失、重放积压）。
pub(super) fn save_state(path: &Path, state: &ChannelState) -> bool {
    let Ok(raw) = serde_json::to_vec(state) else {
        return false;
    };
    crate::utils::atomic_file::write_atomic(path, raw).is_ok()
}

/// 渠道 ID 不随 Chat ID 修改。按消息来源过滤后再计数、截断和生成预览。
pub(super) fn dropped_notice(mut pending: Vec<PendingMessage>, chat_id: i64) -> Option<String> {
    pending.retain(|message| message.chat_id == Some(chat_id));
    if pending.is_empty() {
        return None;
    }
    let lines: Vec<String> = pending
        .iter()
        .take(10)
        .map(|message| {
            let preview: String = message.text.chars().take(40).collect();
            format!("· {preview}")
        })
        .collect();
    let more = pending.len().saturating_sub(10);
    let mut text = format!(
        "CC-Panes 上次退出时有 {} 条消息还没处理，为避免执行过时的指令已丢弃，需要的话请重发：\n{}",
        pending.len(),
        lines.join("\n")
    );
    if more > 0 {
        text.push_str(&format!("\n……另有 {more} 条"));
    }
    Some(text)
}
