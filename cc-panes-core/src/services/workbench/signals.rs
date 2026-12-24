//! 会话信号：prompt / `/clear` / 状态跃迁 / 会话记录路径，以及 fallback 摘要刷新。
use super::state::parse_time;
use super::{
    digest, new_task_id, now_string, project_name, same_project, title_from_prompt, SessionContext,
    WorkbenchService, AUTO_TITLE_CHARS, CLAIM_WINDOW_MINUTES, DIGEST_DEBOUNCE_SECONDS,
    DIGEST_SETTLE_MILLIS, NOISE_MIN_TURNS,
};
use crate::models::workbench::{
    TaskSplit, TaskThread, WorkbenchDigest, WorkbenchLifecycle, WorkbenchSessionRole,
    WorkbenchTask, WorkbenchTaskSession,
};
use crate::services::terminal_service::SessionStatus;
use crate::utils::{AppError, AppResult};
use chrono::{DateTime, Duration, Utc};
use std::path::Path;

/// orchestrator 替 worker 写进 leader 终端的消息，不是用户说的话。
const WORKER_MESSAGE_PREFIXES: &[&str] = &["[worker-report]", "[worker-alert]"];

fn is_user_request(prompt: &str) -> bool {
    super::title::user_text(prompt).is_some_and(|text| {
        !WORKER_MESSAGE_PREFIXES
            .iter()
            .any(|prefix| text.starts_with(prefix))
    })
}

/// 标记完成的任务又收到新要求：回到进行中。
pub(super) fn reopen_done(task: &mut WorkbenchTask) {
    if task.lifecycle == WorkbenchLifecycle::Done {
        task.lifecycle = WorkbenchLifecycle::Active;
        task.done_at = None;
    }
}

impl WorkbenchService {
    // ============ 会话信号 ============

    pub(super) fn new_segment(
        &self,
        task_id: &str,
        session_id: &str,
        context: &SessionContext,
        range_from: i64,
        now: DateTime<Utc>,
        carry: Option<&WorkbenchTaskSession>,
    ) -> WorkbenchTaskSession {
        let role = match &context.binding {
            Some(binding) if binding.is_worker => WorkbenchSessionRole::Worker,
            _ => WorkbenchSessionRole::Main,
        };
        WorkbenchTaskSession {
            task_id: task_id.to_string(),
            session_id: session_id.to_string(),
            cli_tool: if context.cli_tool.is_empty() {
                carry.map(|row| row.cli_tool.clone()).unwrap_or_default()
            } else {
                context.cli_tool.clone()
            },
            role: carry.map(|row| row.role).unwrap_or(role),
            binding_id: context
                .binding
                .as_ref()
                .map(|binding| binding.id.clone())
                .or_else(|| carry.and_then(|row| row.binding_id.clone())),
            resume_id: context
                .resume_id
                .clone()
                .or_else(|| carry.and_then(|row| row.resume_id.clone())),
            transcript_path: None,
            joined_at: now_string(now),
            ended_at: None,
            exit_code: None,
            last_seen_at: carry.and_then(|row| row.last_seen_at.clone()),
            last_turn_end_at: None,
            needs_since: None,
            range_from,
            range_to: None,
            turns: 0,
            first_prompt: None,
            last_prompt: None,
        }
    }

    /// 新会话该进哪个任务（docs/118 §4）。返回 `(task_id, 是否新建)`。
    pub(super) fn resolve_task_for_new_session(
        &self,
        session_id: &str,
        context: &SessionContext,
        prompt: Option<&str>,
        follows: Option<(&WorkbenchTaskSession, TaskSplit)>,
        now: DateTime<Utc>,
    ) -> AppResult<String> {
        // 0. 这个终端就是从某张卡上开的：直接归位（最强的意图）。
        if follows.is_none() {
            if let Some(task_id) = self.take_expected_launch(context, now)? {
                return Ok(task_id);
            }
        }
        let segments = self.repo.list_sessions()?;
        // 1. 编排：worker 归到 leader 所在任务；同一个 binding 的会话归到一起。
        if let Some(binding) = &context.binding {
            if follows.is_none() {
                let leader_task = binding.parent_session_id.as_deref().and_then(|leader| {
                    segments
                        .iter()
                        .find(|row| row.session_id == leader && row.is_current())
                        .map(|row| row.task_id.clone())
                });
                let parent_binding_task = binding.parent_binding_id.as_deref().and_then(|parent| {
                    segments
                        .iter()
                        .rev()
                        .find(|row| row.binding_id.as_deref() == Some(parent))
                        .map(|row| row.task_id.clone())
                });
                let same_binding_task = segments
                    .iter()
                    .rev()
                    .find(|row| row.binding_id.as_deref() == Some(binding.id.as_str()))
                    .map(|row| row.task_id.clone());
                let found = if binding.is_worker {
                    leader_task.or(parent_binding_task).or(same_binding_task)
                } else {
                    same_binding_task
                };
                if let Some(task_id) = found {
                    if self.repo.get_task(&task_id)?.is_some() {
                        return Ok(task_id);
                    }
                }
            }
        }
        // 2. resume：续上的会话挂回原任务。
        if follows.is_none() {
            if let Some(resume) = context.resume_id.as_deref() {
                let previous = segments.iter().rev().find(|row| {
                    row.resume_id.as_deref() == Some(resume) && row.session_id != session_id
                });
                if let Some(row) = previous {
                    if self.repo.get_task(&row.task_id)?.is_some() {
                        return Ok(row.task_id.clone());
                    }
                }
            }
        }
        // 3. 手动建的任务在等认领：同项目、CLI 对得上、还没有会话、在认领窗口内。
        if follows.is_none() {
            if let Some(task_id) = self.claimable_task(context, &segments, now)? {
                return Ok(task_id);
            }
        }
        // 4. 新建。
        self.create_auto_task(session_id, context, prompt, follows, now)
    }

    fn claimable_task(
        &self,
        context: &SessionContext,
        segments: &[WorkbenchTaskSession],
        now: DateTime<Utc>,
    ) -> AppResult<Option<String>> {
        let cutoff = now - Duration::minutes(CLAIM_WINDOW_MINUTES);
        let mut candidates: Vec<WorkbenchTask> = self
            .repo
            .list_tasks(false)?
            .into_iter()
            .filter(|task| task.origin != "auto" && task.lifecycle == WorkbenchLifecycle::Active)
            .filter(|task| task.pending_cli.is_some())
            .filter(|task| task.pending_cli.as_deref() == Some(context.cli_tool.as_str()))
            .filter(|task| same_project(&task.project_path, &context.project_path))
            // 认领窗口从最近一次「准备认领」起算（新建或「继续」都会刷新 updated_at）。
            .filter(|task| parse_time(&task.updated_at).is_some_and(|at| at >= cutoff))
            .filter(|task| !segments.iter().any(|row| row.task_id == task.id))
            .collect();
        candidates.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(candidates.into_iter().next().map(|task| task.id))
    }

    fn create_auto_task(
        &self,
        session_id: &str,
        context: &SessionContext,
        prompt: Option<&str>,
        follows: Option<(&WorkbenchTaskSession, TaskSplit)>,
        now: DateTime<Utc>,
    ) -> AppResult<String> {
        let from_prompt = prompt.and_then(title_from_prompt);
        let binding_title = context
            .binding
            .as_ref()
            .filter(|binding| !binding.title.trim().is_empty())
            .map(|binding| digest::truncate_chars(&binding.title, AUTO_TITLE_CHARS));
        let placeholder = format!(
            "{} · {}",
            if context.cli_tool.is_empty() {
                "agent"
            } else {
                &context.cli_tool
            },
            project_name(&context.project_path)
        );
        let title_placeholder = binding_title.is_none() && from_prompt.is_none();
        let title = binding_title.or(from_prompt).unwrap_or(placeholder);
        let (follows_id, split) = match follows {
            Some((prev, split)) => (Some(prev.task_id.clone()), Some(split)),
            None => (None, None),
        };
        let task = WorkbenchTask {
            id: new_task_id(),
            title,
            title_locked: false,
            title_placeholder,
            goal: None,
            project_path: context.project_path.clone(),
            workspace_name: context.workspace_name.clone(),
            lifecycle: WorkbenchLifecycle::Active,
            snooze_until: None,
            todo_id: context
                .binding
                .as_ref()
                .and_then(|binding| binding.todo_id.clone()),
            parent_id: None,
            follows_id,
            split: split.clone(),
            origin: "auto".to_string(),
            pending_cli: None,
            created_at: now_string(now),
            updated_at: now_string(now),
            last_touched_at: now_string(now),
            done_at: None,
        };
        self.repo.upsert_task(&task)?;
        if let Some(split) = split {
            self.add_event(
                &task.id,
                now,
                "handoff",
                &split.how,
                split.why.as_deref().unwrap_or_default(),
                Some("split"),
                Some(session_id),
            )?;
        }
        tracing::info!(task_id = %task.id, session_id, "[workbench] auto task created");
        Ok(task.id)
    }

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
            task.last_touched_at = now_string(now);
            task.updated_at = now_string(now);
            match task.lifecycle {
                // 归档的任务（防噪音规则或手动）又有人在用：拉回来，不然活着的会话在工作台上看不到。
                WorkbenchLifecycle::Archived => task.lifecycle = WorkbenchLifecycle::Active,
                // 完成的任务只有用户又派了活才算重新开始；后台任务通知、worker 汇报不算。
                WorkbenchLifecycle::Done if prompt.is_none_or(is_user_request) => {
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

    /// hook `session-init(source=clear)`：`/clear` 后的下一条 prompt 开新任务（确定性切段）。
    pub fn note_session_cleared(&self, session_id: &str) -> AppResult<bool> {
        let task_id = {
            let _guard = self.lock();
            let Some(mut segment) = self.repo.current_segment(session_id)? else {
                return Ok(false);
            };
            if segment.turns == 0 {
                // 还没提交过 prompt 的段不必切（连按两次 /clear）。
                return Ok(false);
            }
            segment.range_to = Some(segment.absolute_turn());
            segment.needs_since = None;
            self.repo.upsert_session(&segment)?;
            segment.task_id
        };
        self.emit_changed(Some(&task_id));
        Ok(true)
    }

    /// hook 带来的会话记录路径（`transcript_path`），fallback 摘要据此读最后一条回复。
    pub fn note_transcript_path(&self, session_id: &str, path: &str) -> AppResult<()> {
        if path.trim().is_empty() {
            return Ok(());
        }
        let _guard = self.lock();
        if let Some(mut segment) = self.repo.current_segment(session_id)? {
            if segment.transcript_path.as_deref() != Some(path) {
                segment.transcript_path = Some(path.to_string());
                self.repo.upsert_session(&segment)?;
            }
        }
        Ok(())
    }

    /// 转录末尾最后一条 AI 回复的原文；不知道转录在哪、或 CLI 的格式读不了时为 `None`。
    pub fn transcript_last_reply(&self, session_id: &str) -> Option<String> {
        let segment = self.repo.current_segment(session_id).ok()??;
        let path = segment.transcript_path?;
        digest::last_assistant_message(&segment.cli_tool, Path::new(&path))
    }

    /// 状态机跃迁。返回值 = 是否值得刷新 fallback 摘要（一轮结束 / 等输入 / 报错 / 退出）。
    pub fn note_transition(
        &self,
        session_id: &str,
        from: SessionStatus,
        to: SessionStatus,
    ) -> AppResult<bool> {
        self.note_transition_at(session_id, from, to, Utc::now())
    }

    pub fn note_transition_at(
        &self,
        session_id: &str,
        from: SessionStatus,
        to: SessionStatus,
        now: DateTime<Utc>,
    ) -> AppResult<bool> {
        if from == to {
            return Ok(false);
        }
        let (task_id, digest_due) = {
            let _guard = self.lock();
            let Some(mut segment) = self.repo.current_segment(session_id)? else {
                return Ok(false);
            };
            let mut digest_due = false;
            let mut event: Option<(&str, &str)> = None;
            let busy_before = from.is_busy() || from == SessionStatus::Initializing;
            match to {
                SessionStatus::Idle if busy_before || from == SessionStatus::WaitingInput => {
                    segment.last_turn_end_at = Some(now_string(now));
                    segment.needs_since = None;
                    digest_due = true;
                }
                // 从忙进入等输入 = 一轮跑到一半在等人（授权 / 提问对话框）。从空闲 / 启动中
                // 进入的多半是 PTY 弱判据（刚 resume、回放的回复以问号结尾），不记卡点。
                // 启动中（Initializing）也不算忙：resume 起来就是从它直接跳到等输入。
                SessionStatus::WaitingInput if from.is_busy() => {
                    segment.needs_since.get_or_insert_with(|| now_string(now));
                    event = Some(("blocker", "waiting_input"));
                    digest_due = true;
                }
                SessionStatus::WaitingInput => {}
                SessionStatus::Error => {
                    segment.needs_since.get_or_insert_with(|| now_string(now));
                    event = Some(("blocker", "error"));
                    digest_due = true;
                }
                SessionStatus::Exited => {
                    segment.ended_at = Some(now_string(now));
                    segment.needs_since = None;
                    if busy_before {
                        segment.last_turn_end_at = Some(now_string(now));
                    }
                    event = Some(("step", "session_exited"));
                    digest_due = true;
                }
                _ => {
                    if matches!(from, SessionStatus::WaitingInput | SessionStatus::Error) {
                        segment.needs_since = None;
                    }
                    if to.is_busy() && segment.ended_at.is_some() {
                        // 退出后又活过来（resume 到同一 PTY 不会发生，但状态机会重放）：清退出标记。
                        segment.ended_at = None;
                    }
                }
            }
            self.repo.upsert_session(&segment)?;
            if let Some((kind, code)) = event {
                self.add_event(
                    &segment.task_id,
                    now,
                    kind,
                    "system",
                    "",
                    Some(code),
                    Some(session_id),
                )?;
            }
            if to == SessionStatus::Exited {
                self.apply_noise_rule(&segment.task_id)?;
            }
            (segment.task_id, digest_due)
        };
        self.emit_changed(Some(&task_id));
        Ok(digest_due)
    }

    /// 防噪音（docs/118 §4）：自动建的任务，会话全部退出且总轮数 < 2 → 归档。
    fn apply_noise_rule(&self, task_id: &str) -> AppResult<()> {
        let Some(mut task) = self.repo.get_task(task_id)? else {
            return Ok(());
        };
        if task.origin != "auto" || task.lifecycle != WorkbenchLifecycle::Active {
            return Ok(());
        }
        let sessions = self.repo.sessions_of_task(task_id)?;
        let all_ended = sessions
            .iter()
            .all(|row| row.ended_at.is_some() || !row.is_current());
        let turns: i64 = sessions.iter().map(|row| row.turns).sum();
        let has_children = self
            .repo
            .list_tasks(true)?
            .iter()
            .any(|other| other.parent_id.as_deref() == Some(task_id));
        if all_ended && turns < NOISE_MIN_TURNS && !has_children {
            task.lifecycle = WorkbenchLifecycle::Archived;
            task.updated_at = now_string(Utc::now());
            self.repo.upsert_task(&task)?;
            tracing::debug!(task_id, "[workbench] short session archived as noise");
        }
        Ok(())
    }

    // ============ 摘要 ============

    /// 刷新会话所在任务的 fallback 摘要。`force` = 用户手动刷新（不吃防抖）。
    ///
    /// 防抖只跳过「60 秒内、输入（会话记录大小 + 是否在等输入）没变」的刷新：
    /// 一轮刚结束又来一轮时，后一轮的结果不能被吞掉。
    pub fn refresh_digest(&self, session_id: &str, force: bool) -> AppResult<bool> {
        let now = Utc::now();
        let Some(segment) = self.repo.current_segment(session_id)? else {
            return Ok(false);
        };
        let waiting = self
            .env
            .live_statuses()
            .get(session_id)
            .is_some_and(|live| live.status == SessionStatus::WaitingInput);
        let cursor = segment
            .transcript_path
            .as_deref()
            .and_then(|path| std::fs::metadata(path).ok())
            .map(|meta| format!("bytes:{}", meta.len()))
            .unwrap_or_else(|| format!("turn:{}", segment.absolute_turn()));
        let fingerprint = format!("{cursor}|{waiting}");
        {
            let mut map = self
                .digest_at
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !force {
                if let Some((last, seen)) = map.get(session_id) {
                    if now - *last < Duration::seconds(DIGEST_DEBOUNCE_SECONDS)
                        && *seen == fingerprint
                    {
                        return Ok(false);
                    }
                }
            }
            map.insert(session_id.to_string(), (now, fingerprint));
        }
        let last_assistant = segment
            .transcript_path
            .as_deref()
            .and_then(|path| digest::last_assistant_message(&segment.cli_tool, Path::new(path)));
        let fields = digest::fallback_fields(
            segment.first_prompt.as_deref(),
            last_assistant.as_deref(),
            waiting,
        );
        let stopped_at = fields.stopped_at.or_else(|| {
            segment
                .last_prompt
                .as_deref()
                .and_then(super::title::user_text)
                .map(|text| digest::truncate_chars(&text, digest::FIELD_MAX_CHARS))
        });
        let record = WorkbenchDigest {
            task_id: segment.task_id.clone(),
            session_id: session_id.to_string(),
            source: "fallback".to_string(),
            goal: fields.goal,
            done: None,
            stopped_at,
            needs_you: fields.needs_you,
            next_step: None,
            suggest_done: false,
            generated_at: now_string(now),
            input_cursor: cursor,
        };
        self.repo.upsert_digest(&record)?;
        self.emit_changed(Some(&segment.task_id));
        Ok(true)
    }

    /// 一轮结束后的摘要刷新：先刷一次，再等会话记录落盘后补刷一次。
    ///
    /// Stop hook 常比 CLI 把最后一条回复写进会话记录还早几十毫秒，只刷一次会读到上一条
    /// 中途进度（「还在补查…」），把它当成「停在哪」一直挂着。补刷时记录没变就被防抖跳过。
    /// 会阻塞 [`DIGEST_SETTLE_MILLIS`]，调用方须在独立线程 / blocking 池里调用。
    pub fn refresh_digest_settled(&self, session_id: &str) -> AppResult<bool> {
        let first = self.refresh_digest(session_id, false)?;
        std::thread::sleep(std::time::Duration::from_millis(DIGEST_SETTLE_MILLIS));
        let second = self.refresh_digest(session_id, false)?;
        Ok(first || second)
    }

    /// 刷新一个任务里全部当前段会话的摘要（手动「刷新摘要」）。
    pub fn refresh_task_digest(&self, task_id: &str) -> AppResult<TaskThread> {
        self.require_task(task_id)?;
        let sessions = self.repo.sessions_of_task(task_id)?;
        for row in sessions.iter().filter(|row| row.is_current()) {
            self.refresh_digest(&row.session_id, true)?;
        }
        self.get_thread(task_id)?
            .ok_or_else(|| AppError::NotFound(format!("workbench task not found: {task_id}")))
    }
}
