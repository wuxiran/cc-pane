use super::super::title;
use super::*;

/// orchestrator 替 worker 写进 leader 终端的消息，不是用户说的话。
const WORKER_MESSAGE_PREFIXES: &[&str] = &["[worker-report]", "[worker-alert]"];

fn is_user_request(prompt: &str) -> bool {
    title::user_text(prompt).is_some_and(|text| {
        !WORKER_MESSAGE_PREFIXES
            .iter()
            .any(|prefix| text.starts_with(prefix))
    })
}

impl WorkbenchService {
    /// hook `prompt-before`：用户在 `session_id` 提交了一条 prompt。
    /// 会话还没有任务时按 §4 归组（必要时新建），然后记一轮。`context` 为 `None` 时由环境查。
    pub fn note_prompt(&self, session_id: &str, prompt: Option<&str>) -> AppResult<Option<String>> {
        self.note_prompt_at(session_id, prompt, Utc::now())
    }

    pub fn note_prompt_at(
        &self,
        session_id: &str,
        prompt: Option<&str>,
        now: DateTime<Utc>,
    ) -> AppResult<Option<String>> {
        let prompt = prompt.map(str::trim).filter(|text| !text.is_empty());
        let task_id = {
            let _guard = self.lock();
            let mut segment = match self.repo.current_segment(session_id)? {
                Some(segment) => segment,
                None => {
                    let Some(context) = self.env.session_context(session_id) else {
                        return Ok(None);
                    };
                    let latest = self.repo.latest_segment(session_id)?;
                    let follows = latest.as_ref().map(|prev| {
                        (
                            prev,
                            TaskSplit {
                                at: format!(
                                    "turn:{}",
                                    prev.range_to.unwrap_or(prev.absolute_turn())
                                ),
                                how: "system".to_string(),
                                confidence: None,
                                why: Some("/clear".to_string()),
                            },
                        )
                    });
                    let range_from = latest
                        .as_ref()
                        .map(|prev| prev.range_to.unwrap_or(prev.absolute_turn()))
                        .unwrap_or(0);
                    let task_id = self
                        .resolve_task_for_new_session(session_id, &context, prompt, follows, now)?;
                    self.new_segment(
                        &task_id,
                        session_id,
                        &context,
                        range_from,
                        now,
                        latest.as_ref(),
                    )
                }
            };
            segment.turns += 1;
            if segment.first_prompt.is_none() {
                segment.first_prompt = prompt.map(|text| digest::truncate_chars(text, 2000));
            }
            if prompt.is_some() {
                segment.last_prompt = prompt.map(|text| digest::truncate_chars(text, 2000));
            }
            segment.needs_since = None;
            self.repo.upsert_session(&segment)?;

            let mut task = self.require_task(&segment.task_id)?;
            let first_turn_of_task = task.pending_cli.is_some()
                || self
                    .repo
                    .sessions_of_task(&task.id)?
                    .iter()
                    .map(|row| row.turns)
                    .sum::<i64>()
                    == 1;
            if task.title_placeholder && !task.title_locked {
                if let Some(title) = prompt.and_then(title_from_prompt) {
                    task.title = title;
                    task.title_placeholder = false;
                }
            }
            task.pending_cli = None;
            // 转录核对可能晚于手动完成。保留轮次，但不能重开任务或回拨时间。
            let before_done = task
                .done_at
                .as_deref()
                .and_then(parse_time)
                .is_some_and(|done| now < done);
            if !before_done {
                task.last_touched_at = now_string(now);
                task.updated_at = now_string(now);
            }
            match task.lifecycle {
                // 归档的任务（防噪音规则或手动）又有人在用：拉回来，不然活着的会话在工作台上看不到。
                WorkbenchLifecycle::Archived => task.lifecycle = WorkbenchLifecycle::Active,
                // 完成的任务只有用户又派了活才算重新开始；后台任务通知、worker 汇报不算。
                WorkbenchLifecycle::Done if !before_done && prompt.is_none_or(is_user_request) => {
                    reopen_done(&mut task)
                }
                _ => {}
            }
            self.repo.upsert_task(&task)?;
            if let Some(text) = prompt {
                let kind = if first_turn_of_task { "goal" } else { "step" };
                let short = digest::truncate_chars(text, digest::FIELD_MAX_CHARS);
                // 面板发出去时已经记过同一句（note_sent_prompt），hook 回报的就不再重复记。
                if !self.is_sent_prompt_echo(&task.id, &short, now)? {
                    self.add_event(&task.id, now, kind, "user", &short, None, Some(session_id))?;
                }
            }
            task.id
        };
        self.emit_changed(Some(&task_id));
        Ok(Some(task_id))
    }
}
