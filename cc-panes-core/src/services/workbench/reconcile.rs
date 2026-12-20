//! 对账：把已经活着、但工作台还不认识的 agent 会话直接归入任务。
//!
//! 场景：应用重启后 daemon 里还挂着会话、工作台上线前就开着的会话、hook 没回到本进程的会话。
//! 不等它下一次提交 prompt，一打开工作台就能看到。思路借鉴 wb/try-codex 的
//! `observe` / `reconcile_live`（用启动记录、会话索引、转录补齐第一句话），按本服务的
//! 归组规则（binding → resume → 认领手建卡 → 自动建卡）落地。
use super::state::LiveSessionStatus;
use super::*;
use crate::models::workbench::WorkbenchLifecycle;
use crate::services::terminal_service::SessionStatus;

/// 接入时在脉络里记一笔（前端按 code 本地化）。
pub const ADOPTED_CODE: &str = "adopted";
/// 从卡上开的终端挂上了这张卡。
pub const SESSION_STARTED_CODE: &str = "session_started";

impl WorkbenchService {
    /// 对账一次，返回新接入会话所在的任务 id（去重）。没有新接入时不发变更事件。
    pub fn reconcile_live(&self) -> AppResult<Vec<String>> {
        self.reconcile_live_at(Utc::now())
    }

    pub fn reconcile_live_at(&self, now: DateTime<Utc>) -> AppResult<Vec<String>> {
        let mut live: Vec<(String, LiveSessionStatus)> =
            self.env.live_statuses().into_iter().collect();
        live.sort_by(|a, b| a.0.cmp(&b.0));
        let mut adopted: Vec<String> = Vec::new();
        {
            let _guard = self.lock();
            for (session_id, status) in &live {
                if status.status == SessionStatus::Exited {
                    continue;
                }
                if let Some(task_id) = self.adopt_session(session_id, now)? {
                    if !adopted.contains(&task_id) {
                        adopted.push(task_id);
                    }
                }
            }
        }
        if !adopted.is_empty() {
            self.emit_changed(None);
        }
        Ok(adopted)
    }

    /// 接入一个会话。已经有段（包括 `/clear` 后等下一句的）、不是 agent、
    /// 还没说过话又不是编排 worker 的，都不接。调用方持锁。
    fn adopt_session(&self, session_id: &str, now: DateTime<Utc>) -> AppResult<Option<String>> {
        if self.repo.latest_segment(session_id)?.is_some() {
            return Ok(None);
        }
        let Some(context) = self.env.session_context(session_id) else {
            return Ok(None);
        };
        let history = self.env.session_history(session_id, &context);
        let prompt = history
            .first_prompt
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());
        // 还没说过话的会话等它的第一句 hook 再建卡（docs/118 §4）；worker 跟着 binding 归队；
        // 从卡上开的终端直接挂上那张卡。
        let launched_from_card = self.expects_launch(&context, now);
        if prompt.is_none() && context.binding.is_none() && !launched_from_card {
            return Ok(None);
        }
        let task_id = self.resolve_task_for_new_session(session_id, &context, prompt, None, now)?;
        let mut segment = self.new_segment(&task_id, session_id, &context, 0, now, None);
        segment.turns = history.user_turns.max(i64::from(prompt.is_some()));
        segment.first_prompt = prompt.map(|text| digest::truncate_chars(text, 2000));
        segment.last_prompt = history
            .last_prompt
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .or(prompt)
            .map(|text| digest::truncate_chars(text, 2000));
        self.repo.upsert_session(&segment)?;

        let mut task = self.require_task(&task_id)?;
        // 认领的手建卡、或刚为它新建的卡：第一句话就是目标
        let first_of_task = task.pending_cli.is_some()
            || (task.origin == "auto" && self.repo.sessions_of_task(&task_id)?.len() == 1);
        if task.title_placeholder && !task.title_locked {
            if let Some(title) = prompt.and_then(title_from_prompt) {
                task.title = title;
                task.title_placeholder = false;
            }
        }
        task.pending_cli = None;
        if task.lifecycle == WorkbenchLifecycle::Archived {
            // resume 续上的会话挂回了已归档的卡：会话活着，卡得回到工作台上。
            task.lifecycle = WorkbenchLifecycle::Active;
        }
        task.last_touched_at = now_string(now);
        task.updated_at = now_string(now);
        self.repo.upsert_task(&task)?;
        if let (Some(text), true) = (prompt, first_of_task) {
            let short = digest::truncate_chars(text, digest::FIELD_MAX_CHARS);
            self.add_event(
                &task_id,
                now,
                "goal",
                "user",
                &short,
                None,
                Some(session_id),
            )?;
        }
        let code = if launched_from_card {
            SESSION_STARTED_CODE
        } else {
            ADOPTED_CODE
        };
        self.add_event(
            &task_id,
            now,
            "step",
            "system",
            "",
            Some(code),
            Some(session_id),
        )?;
        Ok(Some(task_id))
    }
}
