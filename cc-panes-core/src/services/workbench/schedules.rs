//! 卡片定时（`TaskThread.schedules[]`）：增删改、暂停恢复、到点触发、运行回报。
//!
//! 触发只在桌面进程里跑（发进会话 / 开新会话都要前端的终端与布局）：后端算出该做什么，
//! 记一条 `pending` 运行、发 [`WORKBENCH_SCHEDULE_FIRE_EVENT`]，前端执行完回报
//! [`WorkbenchService::report_schedule_run`]。前端迟迟不回报就记为错过。
use super::schedule_rules::{
    fire_action, next_run_after, plan_tick, session_target, summarize, upcoming, validate,
    FireAction, TickDecision,
};
use super::{digest, now_string, WorkbenchService};
use crate::models::workbench::{
    TaskThread, WorkbenchSessionRole, WorkbenchTask, WorkbenchTaskSession,
};
use crate::models::workbench_schedule::{
    ScheduleFire, ScheduleOptions, ScheduleRule, SetWorkbenchScheduleRequest, ThreadSchedule,
    WorkbenchSchedule, WorkbenchScheduleRun, WORKBENCH_SCHEDULE_FIRE_EVENT,
};
use crate::services::terminal_service::SessionStatus;
use crate::utils::{AppError, AppResult};
use chrono::{DateTime, Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 前端多久没回报一次触发就算错过（界面没开 / 启动失败）。
pub const PENDING_TIMEOUT_SECONDS: i64 = 180;
/// 契约里每条定时带最近几次运行。
pub const RECENT_RUNS: usize = 5;
/// 一张卡最多挂几条定时。
pub const MAX_SCHEDULES_PER_TASK: usize = 20;
/// 脉络里记 prompt 的长度。
const TIMELINE_PROMPT_CHARS: usize = 80;

/// 编辑器的实时预览：摘要 + 接下来几次（RFC 3339）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulePreview {
    pub summary: String,
    pub next: Vec<String>,
}

fn parse_utc(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

/// 校验规则并给出摘要与接下来 `count` 次（按本地时区）。
pub fn preview_schedule(
    rule: &ScheduleRule,
    options: &ScheduleOptions,
    count: usize,
) -> AppResult<SchedulePreview> {
    preview_schedule_in(rule, options, count, &Local::now())
}

pub fn preview_schedule_in<Tz: TimeZone>(
    rule: &ScheduleRule,
    options: &ScheduleOptions,
    count: usize,
    now: &DateTime<Tz>,
) -> AppResult<SchedulePreview> {
    validate(rule, options)?;
    let probe = WorkbenchSchedule {
        id: String::new(),
        task_id: String::new(),
        rule: rule.clone(),
        options: options.clone(),
        prompt: None,
        enabled: true,
        next_run_at: None,
        run_count: 0,
        queued_for: None,
        anchor_at: now_string(now.with_timezone(&Utc)),
        last_run_at: None,
        created_at: String::new(),
        updated_at: String::new(),
    };
    Ok(SchedulePreview {
        summary: summarize(rule, options),
        next: upcoming(&probe, now, count.clamp(1, 10))
            .into_iter()
            .map(|time| now_string(time.with_timezone(&Utc)))
            .collect(),
    })
}

/// 到点时发的话：定时自己的 prompt → 卡的目标 → 第一句话 → 标题。
fn resolve_prompt(
    schedule: &WorkbenchSchedule,
    task: &WorkbenchTask,
    sessions: &[WorkbenchTaskSession],
) -> String {
    let non_empty = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    non_empty(schedule.prompt.as_deref())
        .or_else(|| non_empty(task.goal.as_deref()))
        .or_else(|| {
            sessions
                .iter()
                .find_map(|session| non_empty(session.first_prompt.as_deref()))
        })
        .unwrap_or_else(|| task.title.clone())
}

/// 开新会话用哪个 CLI：最近加入的会话 → 建卡时选的。
fn resolve_cli(task: &WorkbenchTask, sessions: &[WorkbenchTaskSession]) -> Option<String> {
    sessions
        .iter()
        .max_by(|a, b| a.joined_at.cmp(&b.joined_at))
        .map(|session| session.cli_tool.clone())
        .or_else(|| task.pending_cli.clone())
}

impl WorkbenchService {
    fn require_schedule(&self, task_id: &str, schedule_id: &str) -> AppResult<WorkbenchSchedule> {
        self.repo
            .get_schedule(schedule_id)?
            .filter(|schedule| schedule.task_id == task_id)
            .ok_or_else(|| AppError::NotFound(format!("schedule not found: {schedule_id}")))
    }

    fn thread_after_schedule_change(&self, task_id: &str) -> AppResult<TaskThread> {
        self.emit_changed(Some(task_id));
        self.get_thread(task_id)?
            .ok_or_else(|| AppError::NotFound(format!("workbench task not found: {task_id}")))
    }

    /// 新建或修改一条定时。启用的定时必须还会触发（一次性时间已过、结束日期已过都拒绝）。
    pub fn set_schedule(
        &self,
        task_id: &str,
        request: SetWorkbenchScheduleRequest,
    ) -> AppResult<TaskThread> {
        self.set_schedule_at(task_id, request, Utc::now(), &Local)
    }

    pub fn set_schedule_at<Tz: TimeZone>(
        &self,
        task_id: &str,
        request: SetWorkbenchScheduleRequest,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> AppResult<TaskThread> {
        validate(&request.rule, &request.options)?;
        {
            let _guard = self.lock();
            self.require_task(task_id)?;
            let stamp = now_string(now);
            let existing = match request.id.as_deref().filter(|id| !id.trim().is_empty()) {
                Some(id) => Some(self.require_schedule(task_id, id)?),
                None => None,
            };
            if existing.is_none() {
                let count = self
                    .repo
                    .list_schedules()?
                    .iter()
                    .filter(|schedule| schedule.task_id == task_id)
                    .count();
                if count >= MAX_SCHEDULES_PER_TASK {
                    return Err(AppError::coded(
                        "WORKBENCH_SCHEDULE_LIMIT",
                        format!("一张卡最多 {MAX_SCHEDULES_PER_TASK} 条定时"),
                    ));
                }
            }
            let rule_changed = existing.as_ref().is_none_or(|old| old.rule != request.rule);
            let mut schedule = existing.unwrap_or_else(|| WorkbenchSchedule {
                id: format!("ws-{}", uuid::Uuid::new_v4().simple()),
                task_id: task_id.to_string(),
                rule: request.rule.clone(),
                options: ScheduleOptions::default(),
                prompt: None,
                enabled: true,
                next_run_at: None,
                run_count: 0,
                queued_for: None,
                anchor_at: stamp.clone(),
                last_run_at: None,
                created_at: stamp.clone(),
                updated_at: stamp.clone(),
            });
            if rule_changed {
                schedule.anchor_at = stamp.clone();
            }
            schedule.rule = request.rule;
            schedule.options = request.options;
            schedule.prompt = request
                .prompt
                .map(|prompt| prompt.trim().to_string())
                .filter(|prompt| !prompt.is_empty());
            schedule.enabled = request.enabled.unwrap_or(schedule.enabled);
            schedule.queued_for = None;
            schedule.updated_at = stamp;
            schedule.next_run_at = next_run_after(&schedule, &now.with_timezone(tz))
                .map(|next| now_string(next.with_timezone(&Utc)));
            if schedule.enabled && schedule.next_run_at.is_none() {
                return Err(AppError::coded(
                    "WORKBENCH_SCHEDULE_NEVER_FIRES",
                    "这条定时不会再触发（时间已过、结束日期已过或次数已用完）",
                ));
            }
            self.repo.upsert_schedule(&schedule)?;
        }
        self.thread_after_schedule_change(task_id)
    }

    /// 删一条定时（连同运行历史）。
    pub fn delete_schedule(&self, task_id: &str, schedule_id: &str) -> AppResult<TaskThread> {
        {
            let _guard = self.lock();
            self.require_schedule(task_id, schedule_id)?;
            self.repo.delete_schedule(schedule_id)?;
        }
        self.thread_after_schedule_change(task_id)
    }

    /// 清掉一张卡上的全部定时。
    pub fn clear_schedules(&self, task_id: &str) -> AppResult<TaskThread> {
        {
            let _guard = self.lock();
            self.require_task(task_id)?;
            for schedule in self.repo.list_schedules()? {
                if schedule.task_id == task_id {
                    self.repo.delete_schedule(&schedule.id)?;
                }
            }
        }
        self.thread_after_schedule_change(task_id)
    }

    /// 暂停 / 恢复。恢复时从现在起重新算下一次（暂停期间的不补）。
    pub fn set_schedule_enabled(
        &self,
        task_id: &str,
        schedule_id: &str,
        enabled: bool,
    ) -> AppResult<TaskThread> {
        self.set_schedule_enabled_at(task_id, schedule_id, enabled, Utc::now(), &Local)
    }

    pub fn set_schedule_enabled_at<Tz: TimeZone>(
        &self,
        task_id: &str,
        schedule_id: &str,
        enabled: bool,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> AppResult<TaskThread> {
        {
            let _guard = self.lock();
            let mut schedule = self.require_schedule(task_id, schedule_id)?;
            schedule.enabled = enabled;
            schedule.queued_for = None;
            schedule.updated_at = now_string(now);
            schedule.next_run_at = next_run_after(&schedule, &now.with_timezone(tz))
                .map(|next| now_string(next.with_timezone(&Utc)));
            self.repo.upsert_schedule(&schedule)?;
        }
        self.thread_after_schedule_change(task_id)
    }

    /// 立即运行一次（不影响下一次到期，不计入「最多执行 N 次」）。
    pub fn run_schedule_now(&self, task_id: &str, schedule_id: &str) -> AppResult<TaskThread> {
        let now = Utc::now();
        let live = self.env.live_statuses();
        let fire = {
            let _guard = self.lock();
            let schedule = self.require_schedule(task_id, schedule_id)?;
            let task = self.require_task(task_id)?;
            let pending = self.has_pending_run(&schedule.id)?;
            let (updated, fire) =
                self.fire(&schedule, &task, &live, pending, now, now, "manual")?;
            self.repo.upsert_schedule(&updated)?;
            fire
        };
        if let Some(fire) = fire {
            self.emit_fire(&fire);
        }
        self.thread_after_schedule_change(task_id)
    }

    /// 前端执行完一次触发后回报：sent | launched | failed | missed。`launched` 之后找到
    /// 新会话时可再报一次补上 `session_id`。
    pub fn report_schedule_run(
        &self,
        run_id: &str,
        status: &str,
        session_id: Option<String>,
        detail: Option<String>,
    ) -> AppResult<()> {
        if !matches!(status, "sent" | "launched" | "failed" | "missed") {
            return Err(AppError::coded(
                "WORKBENCH_SCHEDULE_BAD_STATUS",
                format!("unknown schedule run status: {status}"),
            ));
        }
        let task_id = {
            let _guard = self.lock();
            let mut run = self
                .repo
                .get_schedule_run(run_id)?
                .ok_or_else(|| AppError::NotFound(format!("schedule run not found: {run_id}")))?;
            let first_report = run.status == "pending";
            if !first_report && run.status != status {
                // 已经定论（比如超时记了错过）就不再改。
                return Ok(());
            }
            run.status = status.to_string();
            run.session_id = session_id.or(run.session_id);
            run.detail = detail.or(run.detail);
            self.repo.upsert_schedule_run(&run)?;
            if first_report && matches!(status, "failed" | "missed") {
                let text = run.detail.clone().unwrap_or_default();
                self.add_event(
                    &run.task_id,
                    Utc::now(),
                    "blocker",
                    "schedule",
                    &text,
                    Some(&format!("schedule_{status}")),
                    run.session_id.as_deref(),
                )?;
            }
            run.task_id
        };
        self.emit_changed(Some(&task_id));
        Ok(())
    }

    /// 调度一跳：把到期的定时裁决掉，返回要前端执行的触发（同时已经发了事件）。
    pub fn tick_schedules(&self) -> AppResult<Vec<ScheduleFire>> {
        self.tick_schedules_at(Utc::now(), &Local)
    }

    pub fn tick_schedules_at<Tz: TimeZone>(
        &self,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> AppResult<Vec<ScheduleFire>> {
        let schedules = self.repo.list_schedules()?;
        let runs = self.repo.list_schedule_runs()?;
        let stale_pending = runs.iter().any(|run| {
            run.status == "pending"
                && parse_utc(&run.fired_at)
                    .is_some_and(|at| (now - at).num_seconds() > PENDING_TIMEOUT_SECONDS)
        });
        let due = schedules.iter().any(|schedule| {
            schedule.queued_for.is_some() || plan_tick(schedule, now) != TickDecision::Wait
        });
        if !due && !stale_pending {
            return Ok(Vec::new());
        }
        let live = self.env.live_statuses();
        let mut fires = Vec::new();
        let mut touched: Vec<String> = Vec::new();
        {
            let _guard = self.lock();
            for mut run in self.repo.list_schedule_runs()? {
                let expired = run.status == "pending"
                    && parse_utc(&run.fired_at)
                        .is_some_and(|at| (now - at).num_seconds() > PENDING_TIMEOUT_SECONDS);
                if !expired {
                    continue;
                }
                run.status = "missed".to_string();
                run.detail = Some("界面没有执行这次定时（应用窗口没开？）".to_string());
                self.repo.upsert_schedule_run(&run)?;
                self.add_event(
                    &run.task_id,
                    now,
                    "blocker",
                    "schedule",
                    "",
                    Some("schedule_missed"),
                    None,
                )?;
                touched.push(run.task_id.clone());
            }
            let tasks: HashMap<String, WorkbenchTask> = self
                .repo
                .list_tasks(true)?
                .into_iter()
                .map(|task| (task.id.clone(), task))
                .collect();
            for schedule in self.repo.list_schedules()? {
                let Some(task) = tasks.get(&schedule.task_id) else {
                    // 任务已经没了（旧库残留）：定时跟着删
                    self.repo.delete_schedule(&schedule.id)?;
                    continue;
                };
                // 完成 / 归档的卡照样执行（复查本来就是针对做完的事，docs/118 §7.6）
                if let Some(fire) = self.tick_one(schedule, task, &live, now, tz)? {
                    fires.push(fire);
                }
                touched.push(task.id.clone());
            }
        }
        for fire in &fires {
            self.emit_fire(fire);
        }
        touched.sort();
        touched.dedup();
        if !touched.is_empty() {
            self.emit_changed(None);
        }
        Ok(fires)
    }

    fn tick_one<Tz: TimeZone>(
        &self,
        mut schedule: WorkbenchSchedule,
        task: &WorkbenchTask,
        live: &HashMap<String, super::state::LiveSessionStatus>,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> AppResult<Option<ScheduleFire>> {
        let pending = self.has_pending_run(&schedule.id)?;
        // 排着队的那次：会话闲下来就发
        if let Some(queued) = schedule.queued_for.clone().and_then(|at| parse_utc(&at)) {
            if schedule.enabled {
                let target = session_target(&self.main_sessions(task, live)?, pending);
                if target != super::schedule_rules::SessionTarget::Busy {
                    schedule.queued_for = None;
                    let (updated, fire) =
                        self.fire(&schedule, task, live, pending, queued, now, "schedule")?;
                    schedule = updated;
                    self.repo.upsert_schedule(&schedule)?;
                    return Ok(fire);
                }
            }
        }
        let (scheduled_for, catch_up) = match plan_tick(&schedule, now) {
            TickDecision::Wait => return Ok(None),
            TickDecision::Missed { scheduled_for } => {
                self.record_run(
                    &schedule,
                    scheduled_for,
                    now,
                    "missed",
                    None,
                    None,
                    "schedule",
                )?;
                self.add_event(
                    &task.id,
                    now,
                    "blocker",
                    "schedule",
                    "",
                    Some("schedule_missed"),
                    None,
                )?;
                schedule.next_run_at = next_run_after(&schedule, &now.with_timezone(tz))
                    .map(|next| now_string(next.with_timezone(&Utc)));
                schedule.updated_at = now_string(now);
                self.repo.upsert_schedule(&schedule)?;
                return Ok(None);
            }
            TickDecision::Fire {
                scheduled_for,
                catch_up,
            } => (scheduled_for, catch_up),
        };
        let trigger = if catch_up { "catch_up" } else { "schedule" };
        let (mut updated, fire) =
            self.fire(&schedule, task, live, pending, scheduled_for, now, trigger)?;
        updated.next_run_at = next_run_after(&updated, &now.with_timezone(tz))
            .map(|next| now_string(next.with_timezone(&Utc)));
        updated.updated_at = now_string(now);
        self.repo.upsert_schedule(&updated)?;
        Ok(fire)
    }

    /// 执行一次：按会话状态与「上次还没跑完」策略决定发进会话 / 开新会话 / 跳过 / 排队，
    /// 记运行与脉络。返回更新后的定时（调用方负责存）和要交给前端的触发。
    #[allow(clippy::too_many_arguments)]
    fn fire(
        &self,
        schedule: &WorkbenchSchedule,
        task: &WorkbenchTask,
        live: &HashMap<String, super::state::LiveSessionStatus>,
        pending: bool,
        scheduled_for: DateTime<Utc>,
        now: DateTime<Utc>,
        trigger: &str,
    ) -> AppResult<(WorkbenchSchedule, Option<ScheduleFire>)> {
        let mut schedule = schedule.clone();
        let target = session_target(&self.main_sessions(task, live)?, pending);
        let action = fire_action(target, schedule.options.overlap);
        let (session_id, kind) = match action {
            FireAction::SkipBusy => {
                self.record_run(
                    &schedule,
                    scheduled_for,
                    now,
                    "skipped_busy",
                    None,
                    None,
                    trigger,
                )?;
                self.add_event(
                    &task.id,
                    now,
                    "step",
                    "schedule",
                    "",
                    Some("schedule_skipped_busy"),
                    None,
                )?;
                return Ok((schedule, None));
            }
            FireAction::Queue => {
                if schedule.queued_for.is_none() {
                    schedule.queued_for = Some(now_string(scheduled_for));
                    self.record_run(&schedule, scheduled_for, now, "queued", None, None, trigger)?;
                    self.add_event(
                        &task.id,
                        now,
                        "step",
                        "schedule",
                        "",
                        Some("schedule_queued"),
                        None,
                    )?;
                }
                return Ok((schedule, None));
            }
            FireAction::Send(session) => (Some(session), "send"),
            FireAction::Launch => (None, "launch"),
        };
        let sessions = self.repo.sessions_of_task(&task.id)?;
        let prompt = resolve_prompt(&schedule, task, &sessions);
        let run = self.record_run(
            &schedule,
            scheduled_for,
            now,
            "pending",
            Some(kind),
            session_id.clone(),
            trigger,
        )?;
        if trigger != "manual" {
            schedule.run_count = schedule.run_count.saturating_add(1);
        }
        schedule.last_run_at = Some(now_string(now));
        self.add_event(
            &task.id,
            now,
            "step",
            "schedule",
            &digest::truncate_chars(&prompt, TIMELINE_PROMPT_CHARS),
            Some(if kind == "send" {
                "schedule_sent"
            } else {
                "schedule_launched"
            }),
            session_id.as_deref(),
        )?;
        Ok((
            schedule.clone(),
            Some(ScheduleFire {
                run_id: run.id,
                schedule_id: schedule.id.clone(),
                task_id: task.id.clone(),
                action: kind.to_string(),
                session_id,
                prompt,
                cli: resolve_cli(task, &sessions),
                project_path: task.project_path.clone(),
                workspace_name: task.workspace_name.clone(),
            }),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn record_run(
        &self,
        schedule: &WorkbenchSchedule,
        scheduled_for: DateTime<Utc>,
        now: DateTime<Utc>,
        status: &str,
        action: Option<&str>,
        session_id: Option<String>,
        trigger: &str,
    ) -> AppResult<WorkbenchScheduleRun> {
        let run = WorkbenchScheduleRun {
            id: format!("wsr-{}", uuid::Uuid::new_v4().simple()),
            schedule_id: schedule.id.clone(),
            task_id: schedule.task_id.clone(),
            scheduled_for: now_string(scheduled_for),
            fired_at: now_string(now),
            status: status.to_string(),
            action: action.map(str::to_string),
            session_id,
            detail: None,
            trigger: trigger.to_string(),
        };
        self.repo.upsert_schedule_run(&run)?;
        Ok(run)
    }

    fn has_pending_run(&self, schedule_id: &str) -> AppResult<bool> {
        Ok(self
            .repo
            .list_schedule_runs()?
            .iter()
            .any(|run| run.schedule_id == schedule_id && run.status == "pending"))
    }

    /// 卡上当前段 main 会话与它们此刻的终端状态。
    fn main_sessions(
        &self,
        task: &WorkbenchTask,
        live: &HashMap<String, super::state::LiveSessionStatus>,
    ) -> AppResult<Vec<(String, Option<SessionStatus>)>> {
        let mut sessions = self.repo.sessions_of_task(&task.id)?;
        sessions.sort_by(|a, b| a.joined_at.cmp(&b.joined_at));
        Ok(sessions
            .into_iter()
            .filter(|session| session.is_current() && session.role == WorkbenchSessionRole::Main)
            .map(|session| {
                let status = live.get(&session.session_id).map(|live| live.status);
                (session.session_id, status)
            })
            .collect())
    }

    fn emit_fire(&self, fire: &ScheduleFire) {
        let emitter = match self.emitter.read() {
            Ok(slot) => slot.clone(),
            Err(_) => return,
        };
        match serde_json::to_value(fire) {
            Ok(payload) => {
                if let Err(error) = emitter.emit(WORKBENCH_SCHEDULE_FIRE_EVENT, payload) {
                    tracing::warn!(%error, run = %fire.run_id, "[workbench] schedule fire emit failed");
                }
            }
            Err(error) => tracing::warn!(%error, "[workbench] schedule fire encode failed"),
        }
    }

    /// 给契约填上 `schedules[]`（摘要 + 最近运行）。
    pub(super) fn attach_schedules(&self, threads: &mut [TaskThread]) -> AppResult<()> {
        let schedules = self.repo.list_schedules()?;
        if schedules.is_empty() {
            return Ok(());
        }
        let mut runs: HashMap<String, Vec<WorkbenchScheduleRun>> = HashMap::new();
        for run in self.repo.list_schedule_runs()? {
            let list = runs.entry(run.schedule_id.clone()).or_default();
            if list.len() < RECENT_RUNS {
                list.push(run);
            }
        }
        let mut by_task: HashMap<String, Vec<ThreadSchedule>> = HashMap::new();
        for schedule in schedules {
            let summary = summarize(&schedule.rule, &schedule.options);
            let recent_runs = runs.remove(&schedule.id).unwrap_or_default();
            by_task
                .entry(schedule.task_id.clone())
                .or_default()
                .push(ThreadSchedule {
                    schedule,
                    summary,
                    recent_runs,
                });
        }
        for thread in threads.iter_mut() {
            if let Some(list) = by_task.remove(&thread.id) {
                thread.schedules = list;
            }
        }
        Ok(())
    }
}
