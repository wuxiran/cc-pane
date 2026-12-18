//! 定时规则的纯函数：校验、下一次到期、人话摘要、到点裁决。全部可测，不碰存储。
//!
//! 时间一律在调用方给的时区里解释（生产用 `Local`，测试用固定偏移）。cron 解析复用
//! [`crate::services::automation_service::parse_cron`]，日 / 周 / 月规则都先转成 cron 再算。
use crate::models::workbench_schedule::{
    IntervalUnit, MissedPolicy, OverlapPolicy, ScheduleOptions, ScheduleRule, ScheduleWindow,
    WorkbenchSchedule,
};
use crate::services::automation_service::parse_cron;
use crate::services::terminal_service::SessionStatus;
use crate::utils::{AppError, AppResult};
use chrono::{
    DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc,
};

/// 到点后多久内算「准时」，超过就按错过策略处理。调度 30 秒一跳，留两分钟余量。
pub const MISSED_GRACE_SECONDS: i64 = 120;
/// 下一次到期最多往后试这么多步（生效时间段 / 星期过滤会跳过候选）。
const MAX_STEPS: usize = 4000;
/// 「每隔」的下限。
const MIN_INTERVAL_MINUTES: i64 = 1;
const WEEKDAY_NAMES: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
const WEEKDAY_ZH: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];

fn bad(message: impl Into<String>) -> AppError {
    AppError::coded("WORKBENCH_SCHEDULE_INVALID", message.into())
}

pub fn parse_hm(value: &str) -> AppResult<NaiveTime> {
    NaiveTime::parse_from_str(value.trim(), "%H:%M")
        .map_err(|_| bad(format!("时间格式应为 HH:MM：'{value}'")))
}

pub fn parse_date(value: &str) -> AppResult<NaiveDate> {
    NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d")
        .map_err(|_| bad(format!("日期格式应为 YYYY-MM-DD：'{value}'")))
}

/// 一次性时间：RFC 3339，或本地时间 `YYYY-MM-DDTHH:MM[:SS]`。
pub fn parse_once<Tz: TimeZone>(value: &str, tz: &Tz) -> AppResult<DateTime<Tz>> {
    let value = value.trim();
    if let Ok(time) = DateTime::parse_from_rfc3339(value) {
        return Ok(time.with_timezone(tz));
    }
    ["%Y-%m-%dT%H:%M", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M"]
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(value, format).ok())
        .and_then(|naive| to_zoned(tz, naive))
        .ok_or_else(|| bad(format!("无法识别的时间：'{value}'")))
}

/// 本地时间 → 带时区。夏令时跳过的那一小时顺延一小时。
fn to_zoned<Tz: TimeZone>(tz: &Tz, naive: NaiveDateTime) -> Option<DateTime<Tz>> {
    tz.from_local_datetime(&naive).earliest().or_else(|| {
        tz.from_local_datetime(&(naive + Duration::hours(1)))
            .earliest()
    })
}

/// POSIX 5 字段 cron 的星期（0-7，0 和 7 都是周日）→ `cron` crate 的星期（1-7，1 = 周日）。
/// 名字（MON…）、`*`、`?` 原样保留。
pub fn normalize_cron(expr: &str) -> AppResult<String> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(bad(format!(
            "cron 需要 5 个字段（分 时 日 月 周）：'{expr}'"
        )));
    }
    let dow = fields[4]
        .split(',')
        .map(normalize_dow_item)
        .collect::<AppResult<Vec<_>>>()?
        .join(",");
    Ok(format!(
        "{} {} {} {} {dow}",
        fields[0], fields[1], fields[2], fields[3]
    ))
}

fn normalize_dow_item(item: &str) -> AppResult<String> {
    let (range, step) = match item.split_once('/') {
        Some((range, step)) => (range, Some(step)),
        None => (item, None),
    };
    let suffix = step.map(|step| format!("/{step}")).unwrap_or_default();
    let number = |value: &str| -> AppResult<Option<u32>> {
        if value.chars().all(|c| c.is_ascii_digit()) && !value.is_empty() {
            let n: u32 = value
                .parse()
                .map_err(|_| bad(format!("星期取值无效：'{value}'")))?;
            if n > 7 {
                return Err(bad(format!("星期取值应在 0-7：'{value}'")));
            }
            Ok(Some(n))
        } else {
            Ok(None)
        }
    };
    let shift = |n: u32| n % 7 + 1;
    if let Some((from, to)) = range.split_once('-') {
        return match (number(from)?, number(to)?) {
            // 5-7（周五到周日）：7 在 crate 里是周六，拆成 6-7 加周日
            (Some(a), Some(7)) if a > 0 && step.is_none() => Ok(format!("{}-7,1", shift(a))),
            (Some(a), Some(b)) => Ok(format!("{}-{}{suffix}", shift(a), shift(b))),
            _ => Ok(item.to_string()),
        };
    }
    Ok(match number(range)? {
        Some(n) => format!("{}{suffix}", shift(n)),
        None => item.to_string(),
    })
}

fn check_days(days: &[u8]) -> AppResult<()> {
    if let Some(day) = days.iter().find(|day| **day > 6) {
        return Err(bad(format!("星期取值应在 0-6（0 = 周日）：{day}")));
    }
    Ok(())
}

fn check_times(times: &[String]) -> AppResult<Vec<NaiveTime>> {
    if times.is_empty() {
        return Err(bad("至少要一个时间"));
    }
    times.iter().map(|time| parse_hm(time)).collect()
}

/// 规则与选项是否自洽（保存前校验；不判断「还会不会触发」）。
pub fn validate(rule: &ScheduleRule, options: &ScheduleOptions) -> AppResult<()> {
    match rule {
        ScheduleRule::Interval { every, days, .. } => {
            if *every == 0 {
                return Err(bad("间隔至少为 1"));
            }
            check_days(days)?;
        }
        ScheduleRule::Daily { times } => {
            check_times(times)?;
        }
        ScheduleRule::Weekly { days, times } => {
            if days.is_empty() {
                return Err(bad("至少选一天"));
            }
            check_days(days)?;
            check_times(times)?;
        }
        ScheduleRule::Monthly { day, times } => {
            if !(1..=31).contains(day) {
                return Err(bad(format!("每月第几天应在 1-31：{day}")));
            }
            check_times(times)?;
        }
        ScheduleRule::Once { at } => {
            parse_once(at, &Utc)?;
        }
        ScheduleRule::Cron { expr } => {
            parse_cron(&normalize_cron(expr)?)
                .map_err(|error| bad(format!("cron 无效：{error}")))?;
        }
    }
    if let Some(window) = &options.window {
        parse_hm(&window.start)?;
        parse_hm(&window.end)?;
    }
    let start = options.start_date.as_deref().map(parse_date).transpose()?;
    let end = options.end_date.as_deref().map(parse_date).transpose()?;
    if let (Some(start), Some(end)) = (start, end) {
        if end < start {
            return Err(bad("结束日期早于开始日期"));
        }
    }
    if options.max_runs == Some(0) {
        return Err(bad("最多执行次数至少为 1"));
    }
    Ok(())
}

/// 日 / 周 / 月 / 自定义规则对应的 cron（已转成 crate 的星期编号）。
fn rule_crons(rule: &ScheduleRule) -> AppResult<Vec<cron::Schedule>> {
    let at = |times: &[String], day: &str, dow: &str| -> AppResult<Vec<cron::Schedule>> {
        check_times(times)?
            .into_iter()
            .map(|time| parse_cron(&format!("{} {} {day} * {dow}", time.minute(), time.hour())))
            .collect()
    };
    match rule {
        ScheduleRule::Daily { times } => at(times, "*", "*"),
        ScheduleRule::Weekly { days, times } => {
            check_days(days)?;
            let mut sorted = days.clone();
            sorted.sort_unstable();
            sorted.dedup();
            let names: Vec<&str> = sorted
                .iter()
                .map(|day| WEEKDAY_NAMES[*day as usize])
                .collect();
            at(times, "*", &names.join(","))
        }
        ScheduleRule::Monthly { day, times } => at(times, &day.to_string(), "*"),
        ScheduleRule::Cron { expr } => Ok(vec![parse_cron(&normalize_cron(expr)?)?]),
        ScheduleRule::Interval { .. } | ScheduleRule::Once { .. } => Ok(Vec::new()),
    }
}

fn in_window(time: NaiveTime, window: (NaiveTime, NaiveTime)) -> bool {
    let (start, end) = window;
    if start <= end {
        time >= start && time <= end
    } else {
        time >= start || time <= end
    }
}

/// 不晚于 `at` 的最近一次窗口开始。
fn window_start_on_or_before(at: NaiveDateTime, start: NaiveTime) -> NaiveDateTime {
    let today = at.date().and_time(start);
    if today <= at {
        today
    } else {
        today - Duration::days(1)
    }
}

fn interval_step(every: u32, unit: IntervalUnit) -> Duration {
    let minutes = match unit {
        IntervalUnit::Minutes => i64::from(every),
        IntervalUnit::Hours => i64::from(every) * 60,
    };
    Duration::minutes(minutes.max(MIN_INTERVAL_MINUTES))
}

/// 严格晚于 `cursor` 的下一个「每隔」候选（本地时间）。有生效时间段时每天从段首重新数，
/// 能整除一天的间隔按零点对齐（:00 / :30），否则从 `anchor` 起算。
fn next_interval(
    cursor: NaiveDateTime,
    step: Duration,
    window: Option<(NaiveTime, NaiveTime)>,
    anchor: NaiveDateTime,
) -> NaiveDateTime {
    let base = match window {
        Some((start, _)) => window_start_on_or_before(cursor + Duration::seconds(1), start),
        None if Duration::days(1).num_seconds() % step.num_seconds() == 0 => {
            cursor.date().and_time(NaiveTime::MIN)
        }
        None => anchor,
    };
    let step_secs = step.num_seconds();
    let elapsed = (cursor - base).num_seconds();
    let k = if elapsed < 0 {
        0
    } else {
        elapsed / step_secs + 1
    };
    base + Duration::seconds(k * step_secs)
}

/// 下一次到期（严格晚于 `after`）。暂停、次数用完、过了结束日期、一次性已执行 → `None`。
pub fn next_run_after<Tz: TimeZone>(
    schedule: &WorkbenchSchedule,
    after: &DateTime<Tz>,
) -> Option<DateTime<Tz>> {
    if !schedule.enabled {
        return None;
    }
    let options = &schedule.options;
    if options
        .max_runs
        .is_some_and(|max| schedule.run_count >= max)
    {
        return None;
    }
    let tz = after.timezone();
    let window = options
        .window
        .as_ref()
        .and_then(|ScheduleWindow { start, end }| {
            Some((parse_hm(start).ok()?, parse_hm(end).ok()?))
        });
    let end_limit = options
        .end_date
        .as_deref()
        .and_then(|end| parse_date(end).ok())
        .and_then(|end| end.succ_opt())
        .map(|day| day.and_time(NaiveTime::MIN));
    let mut cursor = after.naive_local();
    if let Some(start) = options
        .start_date
        .as_deref()
        .and_then(|day| parse_date(day).ok())
    {
        let first = start.and_time(NaiveTime::MIN) - Duration::seconds(1);
        cursor = cursor.max(first);
    }
    let crons = rule_crons(&schedule.rule).ok()?;
    let anchor = DateTime::parse_from_rfc3339(&schedule.anchor_at)
        .map(|time| time.with_timezone(&tz).naive_local())
        .unwrap_or(cursor);
    for _ in 0..MAX_STEPS {
        let candidate: NaiveDateTime = match &schedule.rule {
            ScheduleRule::Once { at } => {
                if schedule.run_count > 0 {
                    return None;
                }
                let at = parse_once(at, &tz).ok()?.naive_local();
                if at <= cursor {
                    return None;
                }
                at
            }
            ScheduleRule::Interval { every, unit, .. } => {
                next_interval(cursor, interval_step(*every, *unit), window, anchor)
            }
            _ => {
                let zoned = to_zoned(&tz, cursor)?;
                crons
                    .iter()
                    .filter_map(|schedule| schedule.after(&zoned).next())
                    .min()?
                    .naive_local()
            }
        };
        if end_limit.is_some_and(|end| candidate >= end) {
            return None;
        }
        if let Some(window) = window {
            if !in_window(candidate.time(), window) {
                if matches!(schedule.rule, ScheduleRule::Once { .. }) {
                    return None;
                }
                let start = if candidate.time() < window.0 {
                    candidate.date().and_time(window.0)
                } else {
                    (candidate.date() + Duration::days(1)).and_time(window.0)
                };
                cursor = start - Duration::seconds(1);
                continue;
            }
        }
        if let ScheduleRule::Interval { days, .. } = &schedule.rule {
            let weekday = candidate.weekday().num_days_from_sunday() as u8;
            if !days.is_empty() && !days.contains(&weekday) {
                cursor = (candidate.date() + Duration::days(1)).and_time(NaiveTime::MIN)
                    - Duration::seconds(1);
                continue;
            }
        }
        return to_zoned(&tz, candidate);
    }
    None
}

/// 接下来 N 次（编辑器「接下来 3 次」预览用）。
pub fn upcoming<Tz: TimeZone>(
    schedule: &WorkbenchSchedule,
    after: &DateTime<Tz>,
    count: usize,
) -> Vec<DateTime<Tz>> {
    let mut out = Vec::new();
    let mut probe = schedule.clone();
    probe.enabled = true;
    let mut cursor = after.clone();
    while out.len() < count {
        let Some(next) = next_run_after(&probe, &cursor) else {
            break;
        };
        cursor = next.clone();
        out.push(next);
        probe.run_count += 1;
    }
    out
}

// ============ 人话摘要 ============

fn days_label(days: &[u8]) -> Option<String> {
    let mut sorted = days.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    match sorted.as_slice() {
        [] | [0, 1, 2, 3, 4, 5, 6] => None,
        [1, 2, 3, 4, 5] => Some("工作日".to_string()),
        [0, 6] => Some("周末".to_string()),
        list => Some(format!(
            "每周{}",
            list.iter()
                .map(|day| WEEKDAY_ZH[*day as usize])
                .collect::<Vec<_>>()
                .join("、")
        )),
    }
}

fn times_label(times: &[String]) -> String {
    let mut sorted = times.to_vec();
    sorted.sort();
    sorted.join("、")
}

/// 人话摘要，例如「工作日 每 30 分钟 · 09:00–18:00」。MCP 与日志用；界面有自己的本地化版本。
pub fn summarize(rule: &ScheduleRule, options: &ScheduleOptions) -> String {
    let mut text = match rule {
        ScheduleRule::Interval { every, unit, days } => {
            let unit = match unit {
                IntervalUnit::Minutes => "分钟",
                IntervalUnit::Hours => "小时",
            };
            match days_label(days) {
                Some(days) => format!("{days} 每 {every} {unit}"),
                None => format!("每 {every} {unit}"),
            }
        }
        ScheduleRule::Daily { times } => format!("每天 {}", times_label(times)),
        ScheduleRule::Weekly { days, times } => format!(
            "{} {}",
            days_label(days).unwrap_or_else(|| "每天".to_string()),
            times_label(times)
        ),
        ScheduleRule::Monthly { day, times } => {
            format!("每月 {day} 日 {}", times_label(times))
        }
        ScheduleRule::Once { at } => format!("仅一次 {}", at.replace('T', " ")),
        ScheduleRule::Cron { expr } => format!("cron {}", expr.trim()),
    };
    if let Some(window) = &options.window {
        text.push_str(&format!(" · {}–{}", window.start, window.end));
    }
    match (&options.start_date, &options.end_date) {
        (Some(start), Some(end)) => text.push_str(&format!(" · {start} 至 {end}")),
        (Some(start), None) => text.push_str(&format!(" · {start} 起")),
        (None, Some(end)) => text.push_str(&format!(" · 至 {end}")),
        (None, None) => {}
    }
    if let Some(max) = options.max_runs {
        text.push_str(&format!(" · 最多 {max} 次"));
    }
    text
}

// ============ 到点裁决 ============

/// 一次 tick 对单条定时的裁决。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TickDecision {
    Wait,
    /// 到点（或补跑）：执行
    Fire {
        scheduled_for: DateTime<Utc>,
        catch_up: bool,
    },
    /// 错过且策略是跳过：记一笔 missed
    Missed {
        scheduled_for: DateTime<Utc>,
    },
}

pub fn plan_tick(schedule: &WorkbenchSchedule, now: DateTime<Utc>) -> TickDecision {
    if !schedule.enabled {
        return TickDecision::Wait;
    }
    let Some(due) = schedule
        .next_run_at
        .as_deref()
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|time| time.with_timezone(&Utc))
    else {
        return TickDecision::Wait;
    };
    if now < due {
        return TickDecision::Wait;
    }
    if (now - due).num_seconds() <= MISSED_GRACE_SECONDS {
        return TickDecision::Fire {
            scheduled_for: due,
            catch_up: false,
        };
    }
    match schedule.options.missed {
        MissedPolicy::CatchUp => TickDecision::Fire {
            scheduled_for: due,
            catch_up: true,
        },
        MissedPolicy::Skip => TickDecision::Missed { scheduled_for: due },
    }
}

/// 卡上会话此刻的样子：能直接发、在忙、还是一个活的都没有。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionTarget {
    Idle(String),
    Busy,
    None,
}

/// `sessions`：卡上当前段 main 会话的（会话 id，终端状态；不在了为 `None`）。
/// 上一次触发还没被前端执行完（`pending_run`）也算在忙。
pub fn session_target(
    sessions: &[(String, Option<SessionStatus>)],
    pending_run: bool,
) -> SessionTarget {
    if pending_run {
        return SessionTarget::Busy;
    }
    let live: Vec<&(String, Option<SessionStatus>)> = sessions
        .iter()
        .filter(|(_, status)| status.is_some_and(|status| status != SessionStatus::Exited))
        .collect();
    let idle = live
        .iter()
        .rev()
        .find(|(_, status)| *status == Some(SessionStatus::Idle))
        .or_else(|| {
            live.iter()
                .rev()
                .find(|(_, status)| *status == Some(SessionStatus::Error))
        });
    if let Some((id, _)) = idle {
        return SessionTarget::Idle(id.clone());
    }
    if live.is_empty() {
        SessionTarget::None
    } else {
        SessionTarget::Busy
    }
}

/// 结合「上次还没跑完」策略的最终动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FireAction {
    Send(String),
    Launch,
    SkipBusy,
    Queue,
}

pub fn fire_action(target: SessionTarget, overlap: OverlapPolicy) -> FireAction {
    match target {
        SessionTarget::Idle(id) => FireAction::Send(id),
        SessionTarget::None => FireAction::Launch,
        SessionTarget::Busy => match overlap {
            OverlapPolicy::Skip => FireAction::SkipBusy,
            OverlapPolicy::Queue => FireAction::Queue,
            OverlapPolicy::NewSession => FireAction::Launch,
        },
    }
}
