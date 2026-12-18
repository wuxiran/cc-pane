//! 定时规则纯函数：每种规则的下一次到期、生效时间段、开始 / 结束日期、次数上限、一次性、
//! 错过裁决、忙时策略、摘要。时区固定 +08:00，与运行机器无关。
use super::schedule_rules::*;
use crate::models::workbench_schedule::{
    IntervalUnit, MissedPolicy, OverlapPolicy, ScheduleOptions, ScheduleRule, ScheduleWindow,
    WorkbenchSchedule,
};
use crate::services::terminal_service::SessionStatus;
use chrono::{DateTime, Duration, FixedOffset, TimeZone, Utc};

fn tz() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).unwrap()
}

/// 2026-12-18 是周五，12-21 是周一。
fn at(y: i32, m: u32, d: u32, h: u32, mi: u32) -> DateTime<FixedOffset> {
    tz().with_ymd_and_hms(y, m, d, h, mi, 0).unwrap()
}

fn sched(rule: ScheduleRule, options: ScheduleOptions) -> WorkbenchSchedule {
    WorkbenchSchedule {
        id: "s".into(),
        task_id: "t".into(),
        rule,
        options,
        prompt: None,
        enabled: true,
        next_run_at: None,
        run_count: 0,
        queued_for: None,
        anchor_at: at(2026, 12, 17, 10, 0).with_timezone(&Utc).to_rfc3339(),
        last_run_at: None,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

fn next(
    schedule: &WorkbenchSchedule,
    after: DateTime<FixedOffset>,
) -> Option<DateTime<FixedOffset>> {
    next_run_after(schedule, &after)
}

fn every(n: u32, unit: IntervalUnit, days: Vec<u8>) -> ScheduleRule {
    ScheduleRule::Interval {
        every: n,
        unit,
        days,
    }
}

fn window(start: &str, end: &str) -> ScheduleOptions {
    ScheduleOptions {
        window: Some(ScheduleWindow {
            start: start.into(),
            end: end.into(),
        }),
        ..Default::default()
    }
}

fn times(list: &[&str]) -> Vec<String> {
    list.iter().map(|time| time.to_string()).collect()
}

// ============ 每种规则的下一次到期 ============

#[test]
fn interval_that_divides_a_day_aligns_to_midnight() {
    let s = sched(every(30, IntervalUnit::Minutes, vec![]), Default::default());
    assert_eq!(
        next(&s, at(2026, 12, 17, 10, 7)),
        Some(at(2026, 12, 17, 10, 30))
    );
    assert_eq!(
        next(&s, at(2026, 12, 17, 10, 30)),
        Some(at(2026, 12, 17, 11, 0))
    );
    let hours = sched(every(2, IntervalUnit::Hours, vec![]), Default::default());
    assert_eq!(
        next(&hours, at(2026, 12, 17, 23, 1)),
        Some(at(2026, 12, 18, 0, 0))
    );
}

#[test]
fn odd_interval_counts_from_the_anchor() {
    let s = sched(every(7, IntervalUnit::Minutes, vec![]), Default::default());
    // anchor 10:00 → 10:07, 10:14, 10:21
    assert_eq!(
        next(&s, at(2026, 12, 17, 10, 15)),
        Some(at(2026, 12, 17, 10, 21))
    );
}

#[test]
fn interval_inside_active_window_on_workdays() {
    let s = sched(
        every(30, IntervalUnit::Minutes, vec![1, 2, 3, 4, 5]),
        window("09:00", "18:00"),
    );
    assert_eq!(
        next(&s, at(2026, 12, 18, 7, 0)),
        Some(at(2026, 12, 18, 9, 0))
    );
    assert_eq!(
        next(&s, at(2026, 12, 18, 17, 50)),
        Some(at(2026, 12, 18, 18, 0))
    );
    // 周五收工后 → 周一 09:00（跳过周末）
    assert_eq!(
        next(&s, at(2026, 12, 18, 18, 0)),
        Some(at(2026, 12, 21, 9, 0))
    );
}

#[test]
fn window_restarts_counting_each_day() {
    // 7 小时不整除一天：每天仍从 08:00 数起
    let s = sched(
        every(7, IntervalUnit::Hours, vec![]),
        window("08:00", "20:00"),
    );
    assert_eq!(
        next(&s, at(2026, 12, 17, 8, 30)),
        Some(at(2026, 12, 17, 15, 0))
    );
    assert_eq!(
        next(&s, at(2026, 12, 17, 15, 0)),
        Some(at(2026, 12, 18, 8, 0))
    );
}

#[test]
fn overnight_window_wraps_midnight() {
    let s = sched(
        every(1, IntervalUnit::Hours, vec![]),
        window("22:00", "02:00"),
    );
    assert_eq!(
        next(&s, at(2026, 12, 17, 23, 10)),
        Some(at(2026, 12, 18, 0, 0))
    );
    assert_eq!(
        next(&s, at(2026, 12, 18, 2, 0)),
        Some(at(2026, 12, 18, 22, 0))
    );
}

#[test]
fn daily_with_several_times() {
    let s = sched(
        ScheduleRule::Daily {
            times: times(&["14:00", "09:00"]),
        },
        Default::default(),
    );
    assert_eq!(
        next(&s, at(2026, 12, 17, 10, 0)),
        Some(at(2026, 12, 17, 14, 0))
    );
    assert_eq!(
        next(&s, at(2026, 12, 17, 15, 0)),
        Some(at(2026, 12, 18, 9, 0))
    );
}

#[test]
fn weekly_workdays_skip_the_weekend() {
    let s = sched(
        ScheduleRule::Weekly {
            days: vec![1, 2, 3, 4, 5],
            times: times(&["09:00"]),
        },
        Default::default(),
    );
    assert_eq!(
        next(&s, at(2026, 12, 18, 10, 0)),
        Some(at(2026, 12, 21, 9, 0))
    );
    let weekend = sched(
        ScheduleRule::Weekly {
            days: vec![0, 6],
            times: times(&["10:30"]),
        },
        Default::default(),
    );
    assert_eq!(
        next(&weekend, at(2026, 12, 18, 10, 0)),
        Some(at(2026, 12, 19, 10, 30))
    );
}

#[test]
fn monthly_skips_months_without_that_day() {
    let s = sched(
        ScheduleRule::Monthly {
            day: 31,
            times: times(&["09:00"]),
        },
        Default::default(),
    );
    assert_eq!(next(&s, at(2027, 2, 1, 0, 0)), Some(at(2027, 3, 31, 9, 0)));
    let first = sched(
        ScheduleRule::Monthly {
            day: 1,
            times: times(&["08:15"]),
        },
        Default::default(),
    );
    assert_eq!(
        next(&first, at(2026, 12, 17, 0, 0)),
        Some(at(2027, 1, 1, 8, 15))
    );
}

#[test]
fn once_fires_a_single_time() {
    let mut s = sched(
        ScheduleRule::Once {
            at: "2026-12-20T10:30".into(),
        },
        Default::default(),
    );
    assert_eq!(
        next(&s, at(2026, 12, 17, 0, 0)),
        Some(at(2026, 12, 20, 10, 30))
    );
    assert_eq!(next(&s, at(2026, 12, 20, 10, 30)), None, "已过");
    s.run_count = 1;
    assert_eq!(next(&s, at(2026, 12, 17, 0, 0)), None, "执行过就不再触发");
    let rfc = sched(
        ScheduleRule::Once {
            at: "2026-12-20T02:30:00Z".into(),
        },
        Default::default(),
    );
    assert_eq!(
        next(&rfc, at(2026, 12, 17, 0, 0)),
        Some(at(2026, 12, 20, 10, 30))
    );
}

#[test]
fn custom_cron_uses_posix_weekdays() {
    let s = sched(
        ScheduleRule::Cron {
            expr: "0 9 * * 1-5".into(),
        },
        Default::default(),
    );
    // 周六 → 周一（POSIX 1-5 = 周一到周五）
    assert_eq!(
        next(&s, at(2026, 12, 19, 12, 0)),
        Some(at(2026, 12, 21, 9, 0))
    );
    let sunday = sched(
        ScheduleRule::Cron {
            expr: "*/15 8 * * 0".into(),
        },
        Default::default(),
    );
    assert_eq!(
        next(&sunday, at(2026, 12, 18, 12, 0)),
        Some(at(2026, 12, 20, 8, 0))
    );
}

#[test]
fn normalize_cron_maps_weekday_numbers() {
    assert_eq!(normalize_cron("0 9 * * 1-5").unwrap(), "0 9 * * 2-6");
    assert_eq!(normalize_cron("0 9 * * 0,7").unwrap(), "0 9 * * 1,1");
    assert_eq!(normalize_cron("0 9 * * 5-7").unwrap(), "0 9 * * 6-7,1");
    assert_eq!(
        normalize_cron("0 9 * * MON-FRI").unwrap(),
        "0 9 * * MON-FRI"
    );
    assert_eq!(normalize_cron("*/5 * * * *").unwrap(), "*/5 * * * *");
    assert!(normalize_cron("0 9 * *").is_err());
    assert!(normalize_cron("0 9 * * 8").is_err());
}

// ============ 选项 ============

#[test]
fn start_and_end_dates_bound_the_runs() {
    let options = ScheduleOptions {
        start_date: Some("2026-12-25".into()),
        end_date: Some("2026-12-26".into()),
        ..Default::default()
    };
    let s = sched(
        ScheduleRule::Daily {
            times: times(&["09:00"]),
        },
        options,
    );
    assert_eq!(
        next(&s, at(2026, 12, 17, 0, 0)),
        Some(at(2026, 12, 25, 9, 0))
    );
    assert_eq!(
        next(&s, at(2026, 12, 26, 8, 0)),
        Some(at(2026, 12, 26, 9, 0))
    );
    assert_eq!(
        next(&s, at(2026, 12, 26, 9, 0)),
        None,
        "结束日期当天之后不再触发"
    );
}

#[test]
fn max_runs_and_pause_stop_the_schedule() {
    let mut s = sched(
        every(1, IntervalUnit::Hours, vec![]),
        ScheduleOptions {
            max_runs: Some(3),
            ..Default::default()
        },
    );
    s.run_count = 2;
    assert!(next(&s, at(2026, 12, 17, 10, 0)).is_some());
    s.run_count = 3;
    assert_eq!(next(&s, at(2026, 12, 17, 10, 0)), None);
    let mut paused = sched(every(1, IntervalUnit::Hours, vec![]), Default::default());
    paused.enabled = false;
    assert_eq!(next(&paused, at(2026, 12, 17, 10, 0)), None);
}

#[test]
fn upcoming_lists_the_next_three() {
    let s = sched(
        ScheduleRule::Cron {
            expr: "0 */6 * * *".into(),
        },
        Default::default(),
    );
    let list = upcoming(&s, &at(2026, 12, 17, 1, 0), 3);
    assert_eq!(
        list,
        vec![
            at(2026, 12, 17, 6, 0),
            at(2026, 12, 17, 12, 0),
            at(2026, 12, 17, 18, 0)
        ]
    );
}

#[test]
fn validate_rejects_bad_rules() {
    let ok = ScheduleOptions::default();
    assert!(validate(&every(0, IntervalUnit::Minutes, vec![]), &ok).is_err());
    assert!(validate(&every(5, IntervalUnit::Minutes, vec![7]), &ok).is_err());
    assert!(validate(&ScheduleRule::Daily { times: vec![] }, &ok).is_err());
    assert!(validate(
        &ScheduleRule::Daily {
            times: times(&["25:00"])
        },
        &ok
    )
    .is_err());
    assert!(validate(
        &ScheduleRule::Weekly {
            days: vec![],
            times: times(&["09:00"])
        },
        &ok
    )
    .is_err());
    assert!(validate(
        &ScheduleRule::Monthly {
            day: 0,
            times: times(&["09:00"])
        },
        &ok
    )
    .is_err());
    assert!(validate(
        &ScheduleRule::Cron {
            expr: "* * * * * *".into()
        },
        &ok
    )
    .is_err());
    assert!(validate(
        &ScheduleRule::Cron {
            expr: "61 * * * *".into()
        },
        &ok
    )
    .is_err());
    assert!(validate(
        &ScheduleRule::Once {
            at: "tomorrow".into()
        },
        &ok
    )
    .is_err());
    let backwards = ScheduleOptions {
        start_date: Some("2026-12-20".into()),
        end_date: Some("2026-12-19".into()),
        ..Default::default()
    };
    assert!(validate(&every(5, IntervalUnit::Minutes, vec![]), &backwards).is_err());
    let zero = ScheduleOptions {
        max_runs: Some(0),
        ..Default::default()
    };
    assert!(validate(&every(5, IntervalUnit::Minutes, vec![]), &zero).is_err());
    assert!(validate(
        &ScheduleRule::Cron {
            expr: "*/5 9-18 * * 1-5".into()
        },
        &ok
    )
    .is_ok());
}

// ============ 摘要 ============

#[test]
fn summary_reads_like_a_person_wrote_it() {
    assert_eq!(
        summarize(
            &every(30, IntervalUnit::Minutes, vec![1, 2, 3, 4, 5]),
            &window("09:00", "18:00")
        ),
        "工作日 每 30 分钟 · 09:00–18:00"
    );
    assert_eq!(
        summarize(&every(2, IntervalUnit::Hours, vec![]), &Default::default()),
        "每 2 小时"
    );
    assert_eq!(
        summarize(
            &ScheduleRule::Daily {
                times: times(&["14:00", "09:00"])
            },
            &Default::default()
        ),
        "每天 09:00、14:00"
    );
    assert_eq!(
        summarize(
            &ScheduleRule::Weekly {
                days: vec![3, 1],
                times: times(&["10:00"])
            },
            &ScheduleOptions {
                max_runs: Some(5),
                end_date: Some("2027-01-31".into()),
                ..Default::default()
            }
        ),
        "每周一、三 10:00 · 至 2027-01-31 · 最多 5 次"
    );
    assert_eq!(
        summarize(
            &ScheduleRule::Monthly {
                day: 1,
                times: times(&["09:00"])
            },
            &Default::default()
        ),
        "每月 1 日 09:00"
    );
    assert_eq!(
        summarize(
            &ScheduleRule::Once {
                at: "2026-12-20T10:30".into()
            },
            &Default::default()
        ),
        "仅一次 2026-12-20 10:30"
    );
}

// ============ 到点裁决 ============

fn due_at(mut s: WorkbenchSchedule, due: DateTime<Utc>) -> WorkbenchSchedule {
    s.next_run_at = Some(due.to_rfc3339());
    s
}

#[test]
fn plan_tick_fires_on_time_and_handles_missed() {
    let due = Utc.with_ymd_and_hms(2026, 12, 17, 2, 0, 0).unwrap();
    let base = sched(every(1, IntervalUnit::Hours, vec![]), Default::default());
    let s = due_at(base.clone(), due);
    assert_eq!(
        plan_tick(&s, due - Duration::seconds(1)),
        TickDecision::Wait
    );
    assert_eq!(
        plan_tick(&s, due + Duration::seconds(30)),
        TickDecision::Fire {
            scheduled_for: due,
            catch_up: false
        }
    );
    // 睡了一小时：默认补跑一次
    assert_eq!(
        plan_tick(&s, due + Duration::hours(1)),
        TickDecision::Fire {
            scheduled_for: due,
            catch_up: true
        }
    );
    let mut skip = s.clone();
    skip.options.missed = MissedPolicy::Skip;
    assert_eq!(
        plan_tick(&skip, due + Duration::hours(1)),
        TickDecision::Missed { scheduled_for: due }
    );
    let mut paused = s;
    paused.enabled = false;
    assert_eq!(
        plan_tick(&paused, due + Duration::minutes(1)),
        TickDecision::Wait
    );
}

#[test]
fn busy_policy_decides_send_launch_skip_or_queue() {
    let idle = vec![
        ("old".to_string(), Some(SessionStatus::Exited)),
        ("s1".to_string(), Some(SessionStatus::Idle)),
    ];
    assert_eq!(
        session_target(&idle, false),
        SessionTarget::Idle("s1".into())
    );
    assert_eq!(
        session_target(&idle, true),
        SessionTarget::Busy,
        "上一次还在等前端执行"
    );
    let busy = vec![("s1".to_string(), Some(SessionStatus::Thinking))];
    assert_eq!(session_target(&busy, false), SessionTarget::Busy);
    let waiting = vec![("s1".to_string(), Some(SessionStatus::WaitingInput))];
    assert_eq!(
        session_target(&waiting, false),
        SessionTarget::Busy,
        "等授权时不往里塞话"
    );
    let gone = vec![("s1".to_string(), None)];
    assert_eq!(session_target(&gone, false), SessionTarget::None);

    assert_eq!(
        fire_action(SessionTarget::Idle("s1".into()), OverlapPolicy::Skip),
        FireAction::Send("s1".into())
    );
    assert_eq!(
        fire_action(SessionTarget::None, OverlapPolicy::Skip),
        FireAction::Launch
    );
    assert_eq!(
        fire_action(SessionTarget::Busy, OverlapPolicy::Skip),
        FireAction::SkipBusy
    );
    assert_eq!(
        fire_action(SessionTarget::Busy, OverlapPolicy::Queue),
        FireAction::Queue
    );
    assert_eq!(
        fire_action(SessionTarget::Busy, OverlapPolicy::NewSession),
        FireAction::Launch
    );
}
