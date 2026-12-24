//! 从工作台发出去的话：发出去的那一刻就记进脉络，不等 CLI 的 hook 回报。
//!
//! 有的 CLI 根本不回报 prompt 原文，有的要等它真正收下才回报（忙的时候会排队），
//! 用户在面板里发完却看不到自己说的话。这里先记一条；之后 hook 回报同一句时
//! （[`WorkbenchService::is_sent_prompt_echo`]）就不再重复记。
use super::state::parse_time;
use super::{digest, now_string, WorkbenchService};
use crate::utils::AppResult;
use chrono::{DateTime, Utc};

/// hook 回报的 prompt 和面板刚记的那句相同、且在这个时间内，就当成同一句。
pub(super) const SENT_ECHO_WINDOW_SECONDS: i64 = 600;

impl WorkbenchService {
    /// 面板把 `text` 发给了任务的会话（或带着它续接）：立刻记一条「你说的」步骤。
    /// 返回是否真的记了（空文本、和刚记的重复都不记）。
    pub fn note_sent_prompt(
        &self,
        task_id: &str,
        session_id: Option<&str>,
        text: &str,
    ) -> AppResult<bool> {
        self.note_sent_prompt_at(task_id, session_id, text, Utc::now())
    }

    pub(super) fn note_sent_prompt_at(
        &self,
        task_id: &str,
        session_id: Option<&str>,
        text: &str,
        now: DateTime<Utc>,
    ) -> AppResult<bool> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(false);
        }
        {
            let _guard = self.lock();
            let mut task = self.require_task(task_id)?;
            let short = digest::truncate_chars(text, digest::FIELD_MAX_CHARS);
            if self.is_sent_prompt_echo(task_id, &short, now)? {
                return Ok(false);
            }
            self.add_event(task_id, now, "step", "user", &short, None, session_id)?;
            super::signals::reopen_done(&mut task);
            task.last_touched_at = now_string(now);
            task.updated_at = now_string(now);
            self.repo.upsert_task(&task)?;
        }
        self.emit_changed(Some(task_id));
        Ok(true)
    }

    /// 任务里最近一条用户的话就是 `short`，而且是不久前记的。
    pub(super) fn is_sent_prompt_echo(
        &self,
        task_id: &str,
        short: &str,
        now: DateTime<Utc>,
    ) -> AppResult<bool> {
        let Some(latest) = self.repo.latest_user_event(task_id)? else {
            return Ok(false);
        };
        let recent = parse_time(&latest.at)
            .map(|at| (now - at).num_seconds() < SENT_ECHO_WINDOW_SECONDS)
            .unwrap_or(false);
        Ok(recent && latest.text == short)
    }
}
