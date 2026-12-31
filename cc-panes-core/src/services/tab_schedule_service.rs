//! 标签定时任务（docs/127）：增删改、关标签时停、重开时恢复、到点触发、投递回报。
//!
//! 任何进程都可以改定时；[`TabScheduleService::tick`] 只在桌面进程跑，因为投递要前端
//! 找到标签。后端记一条 `pending` 运行、发 [`TAB_SCHEDULE_FIRE_EVENT`]，前端回报
//! [`TabScheduleService::report`]：忙的话由这里按 overlap 决定跳过还是排队。
use crate::events::{EventEmitter, NoopEmitter};
use crate::models::tab_schedule::{
    SetTabScheduleRequest, TabSchedule, TabScheduleFire, TabScheduleRun, TabScheduleView,
    TAB_SCHEDULES_CHANGED_EVENT, TAB_SCHEDULE_FIRE_EVENT,
};
use crate::models::workbench_schedule::{OverlapPolicy, ScheduleOptions, ScheduleRule};
use crate::repository::TabScheduleRepository;
use crate::services::workbench::schedule_rules::{
    next_run_after, plan_tick, summarize, validate, TickDecision,
};
use crate::utils::{AppError, AppResult};
use chrono::{DateTime, Duration, Local, SecondsFormat, TimeZone, Utc};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

/// 前端多久没回报就算错过。
pub const PENDING_TIMEOUT_SECONDS: i64 = 60;
pub const MAX_SCHEDULES_PER_TAB: usize = 20;
/// 关闭 / 删除的定时留多久。
pub const RETENTION_DAYS: i64 = 30;
const RECENT_RUNS: usize = 5;
const MAX_PROMPT_CHARS: usize = 20_000;
/// 与别的进程同时改同一条时重读重试几次。
const MAX_WRITE_ATTEMPTS: usize = 5;

fn stamp(now: DateTime<Utc>) -> String {
    now.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn parse_utc(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

fn trimmed(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// 去掉会被终端当成按键的控制字符（保留换行和制表符）。
fn clean_prompt(prompt: &str) -> AppResult<String> {
    let cleaned: String = prompt
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() {
        return Err(invalid("prompt 不能为空"));
    }
    if cleaned.chars().count() > MAX_PROMPT_CHARS {
        return Err(invalid(format!("prompt 最长 {MAX_PROMPT_CHARS} 字")));
    }
    Ok(cleaned)
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::coded("TAB_SCHEDULE_INVALID", message.into())
}

fn not_found(id: &str) -> AppError {
    AppError::coded(
        "TAB_SCHEDULE_NOT_FOUND",
        format!("tab schedule not found: {id}"),
    )
}

fn never_fires() -> AppError {
    AppError::coded(
        "TAB_SCHEDULE_NEVER_FIRES",
        "这条定时不会再触发（时间已过、结束日期已过或次数已用完）",
    )
}

fn check_rule(rule: &ScheduleRule, options: &ScheduleOptions) -> AppResult<()> {
    validate(rule, options)?;
    if options.overlap == OverlapPolicy::NewSession {
        return Err(invalid("标签定时的 overlap 只能是 skip 或 queue"));
    }
    Ok(())
}

fn next_run<Tz: TimeZone>(schedule: &TabSchedule, now: DateTime<Utc>, tz: &Tz) -> Option<String> {
    next_run_after(&schedule.rule_view(), &now.with_timezone(tz))
        .map(|next| stamp(next.with_timezone(&Utc)))
}

/// 忙的时候是排队还是跳过：手动运行和「仅一次」跳过就没有下次了，一律排队。
fn queues_when_busy(schedule: &TabSchedule, run: &TabScheduleRun) -> bool {
    schedule.options.overlap == OverlapPolicy::Queue
        || run.trigger == "manual"
        || matches!(schedule.rule, ScheduleRule::Once { .. })
}

pub struct TabScheduleService {
    repo: TabScheduleRepository,
    emitter: RwLock<Arc<dyn EventEmitter>>,
    write_lock: Mutex<()>,
    seen: Mutex<Option<String>>,
}

impl TabScheduleService {
    pub fn new(repo: TabScheduleRepository) -> Self {
        Self {
            repo,
            emitter: RwLock::new(Arc::new(NoopEmitter)),
            write_lock: Mutex::new(()),
            seen: Mutex::new(None),
        }
    }

    pub fn set_emitter(&self, emitter: Arc<dyn EventEmitter>) {
        *self
            .emitter
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = emitter;
    }

    fn emit(&self, event: &str, payload: serde_json::Value) {
        let emitter = self
            .emitter
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Err(error) = emitter.emit(event, payload) {
            tracing::warn!(%error, event, "[tab-schedule] emit failed");
        }
    }

    fn emit_changed(&self) {
        self.emit(TAB_SCHEDULES_CHANGED_EVENT, serde_json::Value::Null);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.write_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn views(&self, schedules: Vec<TabSchedule>) -> AppResult<Vec<TabScheduleView>> {
        if schedules.is_empty() {
            return Ok(Vec::new());
        }
        let mut runs: HashMap<String, Vec<TabScheduleRun>> = HashMap::new();
        for run in self.repo.list_runs(None)? {
            let list = runs.entry(run.schedule_id.clone()).or_default();
            if list.len() < RECENT_RUNS {
                list.push(run);
            }
        }
        Ok(schedules
            .into_iter()
            .map(|schedule| TabScheduleView {
                active: schedule.is_active(),
                summary: summarize(&schedule.rule, &schedule.options),
                recent_runs: runs.remove(&schedule.id).unwrap_or_default(),
                schedule,
            })
            .collect())
    }

    fn view(&self, id: &str) -> AppResult<TabScheduleView> {
        self.views(vec![self.require(id)?])?
            .pop()
            .ok_or_else(|| not_found(id))
    }

    fn require(&self, id: &str) -> AppResult<TabSchedule> {
        self.repo
            .get(id)?
            .filter(|schedule| schedule.deleted_at.is_none())
            .ok_or_else(|| not_found(id))
    }

    pub fn get(&self, id: &str) -> AppResult<TabScheduleView> {
        self.view(id)
    }

    /// 未删除的定时；给了标签 / 会话就只要匹配任一个的。
    pub fn list(
        &self,
        tab_id: Option<&str>,
        session_id: Option<&str>,
    ) -> AppResult<Vec<TabScheduleView>> {
        let mut schedules = self.repo.list()?;
        if tab_id.is_some() || session_id.is_some() {
            schedules.retain(|schedule| {
                tab_id == Some(schedule.tab_id.as_str())
                    || (session_id.is_some() && session_id == schedule.session_id.as_deref())
            });
        }
        self.views(schedules)
    }

    pub fn runs(&self, id: &str) -> AppResult<Vec<TabScheduleRun>> {
        self.require(id)?;
        self.repo.list_runs(Some(id))
    }

    /// 读 → 改 → 比较后写；别的进程抢先改了就重读再来。
    fn mutate(
        &self,
        id: &str,
        now: DateTime<Utc>,
        change: impl Fn(&mut TabSchedule) -> AppResult<()>,
    ) -> AppResult<TabSchedule> {
        for _ in 0..MAX_WRITE_ATTEMPTS {
            let mut schedule = self.require(id)?;
            let expected = schedule.updated_at.clone();
            change(&mut schedule)?;
            schedule.updated_at = later_stamp(now, &expected);
            if self.repo.update_if_unchanged(&schedule, &expected)? {
                return Ok(schedule);
            }
        }
        Err(AppError::coded(
            "TAB_SCHEDULE_CONFLICT",
            format!("tab schedule {id} is being changed elsewhere, try again"),
        ))
    }

    /// 新建。`request.tab_id` 必须已经解析好。
    pub fn create(&self, request: SetTabScheduleRequest, by: &str) -> AppResult<TabScheduleView> {
        self.create_at(request, by, Utc::now(), &Local)
    }

    pub fn create_at<Tz: TimeZone>(
        &self,
        request: SetTabScheduleRequest,
        by: &str,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> AppResult<TabScheduleView> {
        check_rule(&request.rule, &request.options)?;
        let prompt = clean_prompt(&request.prompt)?;
        let tab_id = trimmed(request.tab_id)
            .ok_or_else(|| AppError::coded("TAB_NOT_FOUND", "没有找到要挂定时的标签"))?;
        let at = stamp(now);
        let mut schedule = TabSchedule {
            id: format!("ts-{}", uuid::Uuid::new_v4().simple()),
            tab_id,
            tab_title: trimmed(request.tab_title),
            tab_kind: request.tab_kind.unwrap_or_default(),
            pane_id: trimmed(request.pane_id),
            session_id: trimmed(request.session_id),
            project_path: trimmed(request.project_path),
            cli_tool: trimmed(request.cli_tool),
            name: trimmed(request.name),
            prompt,
            rule: request.rule,
            options: request.options,
            enabled: request.enabled.unwrap_or(true),
            next_run_at: None,
            queued_for: None,
            run_requested_at: None,
            last_run_at: None,
            run_count: 0,
            closed_at: None,
            created_by: by.to_string(),
            created_at: at.clone(),
            updated_at: at.clone(),
            anchor_at: at,
            deleted_at: None,
        };
        schedule.next_run_at = next_run(&schedule, now, tz);
        if schedule.enabled && schedule.next_run_at.is_none() {
            return Err(never_fires());
        }
        {
            let _guard = self.lock();
            let count = self
                .repo
                .list()?
                .iter()
                .filter(|item| item.tab_id == schedule.tab_id)
                .count();
            if count >= MAX_SCHEDULES_PER_TAB {
                return Err(AppError::coded(
                    "TAB_SCHEDULE_LIMIT",
                    format!("一个标签最多 {MAX_SCHEDULES_PER_TAB} 条定时"),
                ));
            }
            self.repo.insert(&schedule)?;
        }
        self.emit_changed();
        self.view(&schedule.id)
    }

    /// 修改内容与规则；目标标签不变。
    pub fn update(&self, id: &str, request: SetTabScheduleRequest) -> AppResult<TabScheduleView> {
        self.update_at(id, request, Utc::now(), &Local)
    }

    pub fn update_at<Tz: TimeZone>(
        &self,
        id: &str,
        request: SetTabScheduleRequest,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> AppResult<TabScheduleView> {
        check_rule(&request.rule, &request.options)?;
        let prompt = clean_prompt(&request.prompt)?;
        let name = trimmed(request.name);
        self.mutate(id, now, |schedule| {
            if schedule.rule != request.rule {
                schedule.anchor_at = stamp(now);
            }
            schedule.name = name.clone();
            schedule.prompt = prompt.clone();
            schedule.rule = request.rule.clone();
            schedule.options = request.options.clone();
            schedule.enabled = request.enabled.unwrap_or(schedule.enabled);
            schedule.queued_for = None;
            schedule.next_run_at = next_run(schedule, now, tz);
            if schedule.enabled && schedule.next_run_at.is_none() {
                return Err(never_fires());
            }
            Ok(())
        })?;
        self.emit_changed();
        self.view(id)
    }

    /// 暂停 / 恢复。
    pub fn set_enabled(&self, id: &str, enabled: bool) -> AppResult<TabScheduleView> {
        self.set_enabled_at(id, enabled, Utc::now(), &Local)
    }

    pub fn set_enabled_at<Tz: TimeZone>(
        &self,
        id: &str,
        enabled: bool,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> AppResult<TabScheduleView> {
        self.mutate(id, now, |schedule| {
            schedule.enabled = enabled;
            schedule.queued_for = None;
            schedule.next_run_at = next_run(schedule, now, tz);
            if enabled && schedule.next_run_at.is_none() {
                return Err(never_fires());
            }
            Ok(())
        })?;
        self.emit_changed();
        self.view(id)
    }

    /// 登记一次立即运行，桌面下一跳执行。暂停的也可以跑；标签关了不行。
    pub fn run_now(&self, id: &str) -> AppResult<TabScheduleView> {
        let now = Utc::now();
        self.mutate(id, now, |schedule| {
            if schedule.closed_at.is_some() {
                return Err(AppError::coded("TAB_NOT_FOUND", "这个标签已经关闭"));
            }
            schedule.run_requested_at = Some(stamp(now));
            Ok(())
        })?;
        self.emit_changed();
        self.view(id)
    }

    /// 软删除，[`RETENTION_DAYS`] 天后清掉。
    pub fn delete(&self, id: &str) -> AppResult<()> {
        let now = Utc::now();
        self.mutate(id, now, |schedule| {
            schedule.deleted_at = Some(stamp(now));
            Ok(())
        })?;
        self.emit_changed();
        Ok(())
    }

    /// 标签关了：它们的定时停下。返回被停下的（原本还会触发的）。
    pub fn tabs_closed(&self, tab_ids: &[String]) -> AppResult<Vec<TabSchedule>> {
        let now = Utc::now();
        let mut stopped = Vec::new();
        let mut changed = false;
        for schedule in self.repo.list()? {
            if schedule.closed_at.is_some() || !tab_ids.contains(&schedule.tab_id) {
                continue;
            }
            self.mutate(&schedule.id, now, |item| {
                item.closed_at = Some(stamp(now));
                item.queued_for = None;
                item.run_requested_at = None;
                Ok(())
            })?;
            changed = true;
            if schedule.is_active() {
                stopped.push(schedule);
            }
        }
        if changed {
            self.emit_changed();
        }
        Ok(stopped)
    }

    /// 标签重新打开（id 可能变了）：恢复它的定时。关闭期间错过的不补。
    pub fn tab_reopened(&self, old_tab_id: &str, new_tab_id: &str) -> AppResult<usize> {
        self.tab_reopened_at(old_tab_id, new_tab_id, Utc::now(), &Local)
    }

    pub fn tab_reopened_at<Tz: TimeZone>(
        &self,
        old_tab_id: &str,
        new_tab_id: &str,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> AppResult<usize> {
        if new_tab_id.trim().is_empty() {
            return Err(invalid("newTabId 不能为空"));
        }
        let mut restored = 0;
        for schedule in self.repo.list()? {
            if schedule.closed_at.is_none() || schedule.tab_id != old_tab_id {
                continue;
            }
            self.mutate(&schedule.id, now, |item| {
                item.tab_id = new_tab_id.to_string();
                item.closed_at = None;
                item.next_run_at = next_run(item, now, tz);
                Ok(())
            })?;
            restored += 1;
        }
        if restored > 0 {
            self.emit_changed();
        }
        Ok(restored)
    }

    // ============ 到点触发（只在桌面进程） ============

    pub fn tick(&self) -> AppResult<Vec<TabScheduleFire>> {
        self.tick_at(Utc::now(), &Local)
    }

    pub fn tick_at<Tz: TimeZone>(
        &self,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> AppResult<Vec<TabScheduleFire>> {
        self.repo
            .purge(&stamp(now - Duration::days(RETENTION_DAYS)))?;
        let schedules = self.repo.list()?;
        let mut fires = Vec::new();
        if !schedules.is_empty() {
            let runs = self.repo.list_runs(None)?;
            let mut in_flight = Vec::new();
            for run in runs.iter().filter(|run| run.status == "pending") {
                if self.expire(run, now)? {
                    continue;
                }
                in_flight.push(run.schedule_id.clone());
            }
            for schedule in schedules {
                if schedule.closed_at.is_some() || in_flight.contains(&schedule.id) {
                    continue;
                }
                let id = schedule.id.clone();
                match self.tick_one(schedule, &runs, now, tz) {
                    Ok(Some(fire)) => fires.push(fire),
                    Ok(None) => {}
                    // 一条坏了不拖累其他的
                    Err(error) => tracing::warn!(%error, %id, "[tab-schedule] tick failed"),
                }
            }
        }
        for fire in &fires {
            match serde_json::to_value(fire) {
                Ok(payload) => self.emit(TAB_SCHEDULE_FIRE_EVENT, payload),
                Err(error) => tracing::warn!(%error, "[tab-schedule] fire encode failed"),
            }
        }
        self.notice_changes()?;
        Ok(fires)
    }

    /// 别的进程（MCP 所在的 daemon、手机所在的 web）改了库：替它们发刷新事件。
    fn notice_changes(&self) -> AppResult<()> {
        let current = self.repo.fingerprint()?;
        let changed = {
            let mut seen = self
                .seen
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let changed = seen.as_ref().is_some_and(|last| *last != current);
            *seen = Some(current);
            changed
        };
        if changed {
            self.emit_changed();
        }
        Ok(())
    }

    fn expire(&self, run: &TabScheduleRun, now: DateTime<Utc>) -> AppResult<bool> {
        let expired = parse_utc(&run.fired_at)
            .is_none_or(|at| (now - at).num_seconds() > PENDING_TIMEOUT_SECONDS);
        if expired {
            let mut run = run.clone();
            run.status = "missed".to_string();
            run.detail = Some("界面没有执行这次定时（应用窗口没开？）".to_string());
            self.repo.upsert_run(&run)?;
            // 运行记录变了但定时本身没变：碰一下 updated_at 让各端刷新
            self.touch(&run.schedule_id, now)?;
        }
        Ok(expired)
    }

    fn touch(&self, id: &str, now: DateTime<Utc>) -> AppResult<()> {
        match self.mutate(id, now, |_| Ok(())) {
            Ok(_) => Ok(()),
            Err(error) if error.code() == Some("TAB_SCHEDULE_NOT_FOUND") => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn tick_one<Tz: TimeZone>(
        &self,
        schedule: TabSchedule,
        runs: &[TabScheduleRun],
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> AppResult<Option<TabScheduleFire>> {
        let expected = schedule.updated_at.clone();
        let mut next = schedule.clone();
        let decision = plan_tick(&schedule.rule_view(), now);
        if decision != TickDecision::Wait {
            next.next_run_at = next_run(&schedule, now, tz);
        }
        // 排着队的那次：沿用同一条运行记录再试
        let queued = schedule.queued_for.as_ref().and_then(|_| {
            runs.iter()
                .find(|run| run.schedule_id == schedule.id && run.status == "queued")
                .cloned()
        });
        next.queued_for = queued.as_ref().and(schedule.queued_for.clone());
        let run = if schedule.run_requested_at.is_some() {
            next.run_requested_at = None;
            Some(queued.unwrap_or_else(|| new_run(&schedule, now, now, "manual")))
        } else if let Some(run) = queued {
            Some(run)
        } else {
            match decision {
                TickDecision::Wait => None,
                TickDecision::Missed { scheduled_for } => {
                    let mut run = new_run(&schedule, scheduled_for, now, "schedule");
                    run.status = "missed".to_string();
                    if self.save(&mut next, &expected, now)? {
                        self.repo.upsert_run(&run)?;
                    }
                    return Ok(None);
                }
                TickDecision::Fire {
                    scheduled_for,
                    catch_up,
                } => Some(new_run(
                    &schedule,
                    scheduled_for,
                    now,
                    if catch_up { "catch_up" } else { "schedule" },
                )),
            }
        };
        let Some(mut run) = run else {
            if next != schedule {
                self.save(&mut next, &expected, now)?;
            }
            return Ok(None);
        };
        // 有人同时改了这条：这一跳不发，下一跳按新内容重来
        if next != schedule && !self.save(&mut next, &expected, now)? {
            return Ok(None);
        }
        run.status = "pending".to_string();
        run.fired_at = stamp(now);
        self.repo.upsert_run(&run)?;
        Ok(Some(TabScheduleFire {
            run_id: run.id,
            schedule_id: schedule.id,
            tab_id: schedule.tab_id,
            pane_id: schedule.pane_id,
            tab_kind: schedule.tab_kind,
            prompt: schedule.prompt,
        }))
    }

    fn save(
        &self,
        schedule: &mut TabSchedule,
        expected: &str,
        now: DateTime<Utc>,
    ) -> AppResult<bool> {
        schedule.updated_at = later_stamp(now, expected);
        self.repo.update_if_unchanged(schedule, expected)
    }

    /// 前端投递完：`sent` | `busy` | `failed`。
    pub fn report(
        &self,
        run_id: &str,
        status: &str,
        session_id: Option<String>,
        detail: Option<String>,
    ) -> AppResult<()> {
        self.report_at(run_id, status, session_id, detail, Utc::now(), &Local)
    }

    pub fn report_at<Tz: TimeZone>(
        &self,
        run_id: &str,
        status: &str,
        session_id: Option<String>,
        detail: Option<String>,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> AppResult<()> {
        if !matches!(status, "sent" | "busy" | "failed") {
            return Err(invalid(format!("unknown tab schedule status: {status}")));
        }
        let mut run = self
            .repo
            .get_run(run_id)?
            .ok_or_else(|| not_found(run_id))?;
        // 超时后才回报「已发出」也要如实记下；其余已定论的不改。
        let late_sent = run.status == "missed" && status == "sent";
        if run.status != "pending" && !late_sent {
            return Ok(());
        }
        let session_id = trimmed(session_id);
        let schedule = match self.require(&run.schedule_id) {
            Ok(schedule) => Some(schedule),
            Err(error) if error.code() == Some("TAB_SCHEDULE_NOT_FOUND") => None,
            Err(error) => return Err(error),
        };
        let queue = status == "busy"
            && schedule
                .as_ref()
                .is_some_and(|s| s.closed_at.is_none() && queues_when_busy(s, &run));
        run.status = match status {
            "busy" if queue => "queued",
            "busy" => "skipped_busy",
            other => other,
        }
        .to_string();
        run.session_id = session_id.clone().or(run.session_id);
        run.detail = trimmed(detail);
        self.repo.upsert_run(&run)?;
        if schedule.is_some() {
            self.mutate(&run.schedule_id, now, |item| {
                item.queued_for = queue.then(|| run.scheduled_for.clone());
                if session_id.is_some() {
                    item.session_id = session_id.clone();
                }
                if status == "sent" {
                    item.last_run_at = Some(stamp(now));
                    if run.trigger != "manual" {
                        item.run_count = item.run_count.saturating_add(1);
                        // 次数用完就不再有下一次
                        if item.next_run_at.is_some() && next_run(item, now, tz).is_none() {
                            item.next_run_at = None;
                        }
                    }
                }
                Ok(())
            })?;
        }
        self.emit_changed();
        Ok(())
    }
}

/// 改动时间严格递增：同一毫秒里改两次也能被比较后写入和指纹看出来。
fn later_stamp(now: DateTime<Utc>, previous: &str) -> String {
    match parse_utc(previous) {
        Some(last) if now <= last => stamp(last + Duration::milliseconds(1)),
        _ => stamp(now),
    }
}

fn new_run(
    schedule: &TabSchedule,
    scheduled_for: DateTime<Utc>,
    now: DateTime<Utc>,
    trigger: &str,
) -> TabScheduleRun {
    TabScheduleRun {
        id: format!("tsr-{}", uuid::Uuid::new_v4().simple()),
        schedule_id: schedule.id.clone(),
        tab_id: schedule.tab_id.clone(),
        scheduled_for: stamp(scheduled_for),
        fired_at: stamp(now),
        status: "pending".to_string(),
        session_id: None,
        detail: None,
        trigger: trigger.to_string(),
    }
}

#[cfg(test)]
#[path = "tab_schedule_service_tests.rs"]
mod tests;
