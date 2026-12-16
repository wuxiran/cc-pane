//! 用户输入字数：统计、累加与落库。

use super::UsageStatsService;
use crate::models::UsageStatsDelta;
use crate::utils::{error::AppError, AppResult};
use chrono::Local;
use tracing::debug;

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub(super) struct UsageKey {
    pub(super) date: String,
    pub(super) cli_tool: String,
    pub(super) workspace_name: String,
}

impl UsageStatsService {
    pub fn record_input(&self, session_id: &str, raw_text: &str) -> AppResult<()> {
        self.record_input_chars(session_id, count_input_chars(raw_text) as u32)
    }

    pub fn record_input_chars(&self, session_id: &str, char_count: u32) -> AppResult<()> {
        if char_count == 0 {
            return Ok(());
        }

        let (cli_tool, workspace_name) = self.resolve_pty_context(session_id);
        let key = UsageKey {
            date: today_string(),
            cli_tool,
            workspace_name,
        };
        let mut pending = self
            .pending_inputs
            .lock()
            .map_err(|_| AppError::from("Usage input accumulator lock poisoned"))?;
        *pending.entry(key).or_insert(0) += u64::from(char_count);
        Ok(())
    }

    /// 把累积的输入增量写库。写失败时，**没写进去的**增量放回累加器（Codex S2 第二轮 #10：
    /// 原来先 `mem::take` 再写，写失败就丢了）；已经写进去的不放回，避免重复计数。
    pub fn flush_pending(&self) -> AppResult<()> {
        let pending = {
            let mut guard = self
                .pending_inputs
                .lock()
                .map_err(|_| AppError::from("Usage input accumulator lock poisoned"))?;
            std::mem::take(&mut *guard)
        };

        let mut remaining = pending.into_iter();
        while let Some((key, char_count)) = remaining.next() {
            let delta = UsageStatsDelta {
                date: key.date.clone(),
                cli_tool: key.cli_tool.clone(),
                workspace_name: key.workspace_name.clone(),
                char_count,
                ..UsageStatsDelta::default()
            };
            let Some(_permit) = self.background_write_gate.try_write() else {
                debug!("Usage input flush paused: database writes are paused");
                self.restore_pending(std::iter::once((key, char_count)).chain(remaining));
                return Ok(());
            };
            if let Err(error) = self.repo.upsert_pty_input(&delta) {
                self.restore_pending(std::iter::once((key, char_count)).chain(remaining));
                return Err(AppError::from(error));
            }
        }
        Ok(())
    }

    fn restore_pending(&self, unsaved: impl Iterator<Item = (UsageKey, u64)>) {
        let mut guard = self
            .pending_inputs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (key, char_count) in unsaved {
            *guard.entry(key).or_insert(0) += char_count;
        }
    }
}

fn today_string() -> String {
    Local::now().date_naive().format("%Y-%m-%d").to_string()
}

pub fn count_input_chars(raw_text: &str) -> u64 {
    let mut count = 0;
    let mut chars = raw_text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                let _ = chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }

        if should_count_input_char(ch) {
            count += 1;
        }
    }
    count
}

fn should_count_input_char(ch: char) -> bool {
    ch == '\t' || (ch >= ' ' && ch != '\u{7f}')
}
