//! 卡片定时的服务层：存取、到点触发（发进会话 / 开新会话）、忙时策略、错过策略、
//! 前端回报、超时、删卡 / 合并、契约输出。
use super::test_support::{all, service};
use super::*;
use crate::events::EventEmitter;
use crate::models::workbench::CreateWorkbenchTaskRequest;
use crate::models::workbench_schedule::{
    IntervalUnit, MissedPolicy, OverlapPolicy, ScheduleOptions, ScheduleRule,
    SetWorkbenchScheduleRequest, WORKBENCH_SCHEDULE_FIRE_EVENT,
};
use crate::services::terminal_service::SessionStatus;
use chrono::{Duration, FixedOffset, TimeZone, Utc};
use serde_json::Value;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Capture(Mutex<Vec<(String, Value)>>);

impl EventEmitter for Capture {
    fn emit(&self, event: &str, payload: Value) -> anyhow::Result<()> {
        self.0.lock().unwrap().push((event.to_string(), payload));
        Ok(())
    }
}

impl Capture {
    fn fires(&self) -> Vec<Value> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|(event, _)| event == WORKBENCH_SCHEDULE_FIRE_EVENT)
            .map(|(_, payload)| payload.clone())
            .collect()
    }
}

fn tz() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).unwrap()
}

/// 本地 +08:00 的时刻（转成 UTC 给服务）。
fn local(d: u32, h: u32, mi: u32) -> chrono::DateTime<Utc> {
    tz().with_ymd_and_hms(2026, 12, d, h, mi, 0)
        .unwrap()
        .with_timezone(&Utc)
}

fn hourly(options: ScheduleOptions) -> SetWorkbenchScheduleRequest {
    SetWorkbenchScheduleRequest {
        id: None,
        rule: ScheduleRule::Interval {
            every: 1,
            unit: IntervalUnit::Hours,
            days: vec![],
        },
        options,
        prompt: None,
        enabled: None,
    }
}

fn manual_task(svc: &WorkbenchService) -> String {
    svc.create_task(CreateWorkbenchTaskRequest {
        title: "巡检".into(),
        goal: Some("检查一下有没有新报错".into()),
        project_path: "/repo/a".into(),
        workspace_name: Some("ws".into()),
        pending_cli: Some("codex".into()),
        ..Default::default()
    })
    .unwrap()
    .id
}

/// 自动建的卡，挂着会话 s1。
fn session_task(svc: &WorkbenchService, env: &super::test_support::FakeEnv) -> String {
    env.agent("s1", "claude", "/repo/a");
    svc.note_prompt("s1", Some("看看 CI 有没有挂"))
        .unwrap()
        .unwrap()
}

fn set(svc: &WorkbenchService, task: &str, request: SetWorkbenchScheduleRequest) -> String {
    let thread = svc
        .set_schedule_at(task, request, local(17, 10, 5), &tz())
        .unwrap();
    thread.schedules.last().unwrap().schedule.id.clone()
}

fn schedule_of(
    svc: &WorkbenchService,
    task: &str,
) -> crate::models::workbench_schedule::ThreadSchedule {
    svc.get_thread(task).unwrap().unwrap().schedules[0].clone()
}

#[test]
fn set_schedule_shows_up_in_the_thread_with_summary_and_next_run() {
    let (svc, _env) = service();
    let task = manual_task(&svc);
    set(&svc, &task, hourly(ScheduleOptions::default()));
    let entry = schedule_of(&svc, &task);
    assert_eq!(entry.summary, "每 1 小时");
    assert!(entry.schedule.enabled);
    assert_eq!(
        entry.schedule.next_run_at.as_deref(),
        Some(
            local(17, 11, 0)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                .as_str()
        )
    );
    // 契约序列化：schedules[] 扁平带 rule / summary / nextRunAt / recentRuns
    let json = serde_json::to_value(svc.get_thread(&task).unwrap().unwrap()).unwrap();
    let first = &json["schedules"][0];
    assert_eq!(first["rule"]["kind"], "interval");
    assert_eq!(first["summary"], "每 1 小时");
    assert!(first["nextRunAt"].is_string());
    assert!(first["recentRuns"].is_array());
}

#[test]
fn schedule_that_never_fires_is_rejected() {
    let (svc, _env) = service();
    let task = manual_task(&svc);
    let past = SetWorkbenchScheduleRequest {
        rule: ScheduleRule::Once {
            at: "2026-12-01T09:00".into(),
        },
        ..hourly(ScheduleOptions::default())
    };
    assert!(svc
        .set_schedule_at(&task, past, local(17, 10, 0), &tz())
        .is_err());
    assert!(svc
        .set_schedule_at(&task, hourly(Default::default()), local(17, 10, 0), &tz())
        .is_ok());
    assert!(svc
        .set_schedule_at(
            "missing",
            hourly(Default::default()),
            local(17, 10, 0),
            &tz()
        )
        .is_err());
}

#[test]
fn due_schedule_without_a_live_session_launches_a_new_one() {
    let (svc, _env) = service();
    let capture = Arc::new(Capture::default());
    svc.set_emitter(capture.clone());
    let task = manual_task(&svc);
    set(&svc, &task, hourly(Default::default()));
    assert!(svc
        .tick_schedules_at(local(17, 10, 30), &tz())
        .unwrap()
        .is_empty());
    let fires = svc
        .tick_schedules_at(local(17, 11, 0) + Duration::seconds(20), &tz())
        .unwrap();
    assert_eq!(fires.len(), 1);
    let fire = &fires[0];
    assert_eq!(fire.action, "launch");
    assert_eq!(
        fire.prompt, "检查一下有没有新报错",
        "没写 prompt 就用卡的目标"
    );
    assert_eq!(fire.cli.as_deref(), Some("codex"));
    assert_eq!(fire.project_path, "/repo/a");
    assert_eq!(capture.fires().len(), 1);
    assert_eq!(capture.fires()[0]["action"], "launch");

    let entry = schedule_of(&svc, &task);
    assert_eq!(entry.schedule.run_count, 1);
    assert_eq!(entry.recent_runs[0].status, "pending");
    assert_eq!(
        entry
            .schedule
            .next_run_at
            .as_deref()
            .map(|at| at.starts_with("2026-12-17T04:00")),
        Some(true)
    );
    let thread = svc.get_thread(&task).unwrap().unwrap();
    let last = thread.timeline.last().unwrap();
    assert_eq!(last.by, "schedule");
    assert_eq!(last.code.as_deref(), Some("schedule_launched"));

    // 前端开好了：回报 launched，随后补上会话 id
    svc.report_schedule_run(&fire.run_id, "launched", None, None)
        .unwrap();
    svc.report_schedule_run(&fire.run_id, "launched", Some("s9".into()), None)
        .unwrap();
    let run = &schedule_of(&svc, &task).recent_runs[0];
    assert_eq!(run.status, "launched");
    assert_eq!(run.session_id.as_deref(), Some("s9"));
    assert!(svc
        .report_schedule_run(&fire.run_id, "bogus", None, None)
        .is_err());
}

#[test]
fn due_schedule_sends_into_the_idle_session_with_its_own_prompt() {
    let (svc, env) = service();
    let task = session_task(&svc, &env);
    env.status("s1", SessionStatus::Idle);
    let request = SetWorkbenchScheduleRequest {
        prompt: Some("  跑一遍测试  ".into()),
        ..hourly(Default::default())
    };
    set(&svc, &task, request);
    let fires = svc.tick_schedules_at(local(17, 11, 0), &tz()).unwrap();
    assert_eq!(fires[0].action, "send");
    assert_eq!(fires[0].session_id.as_deref(), Some("s1"));
    assert_eq!(fires[0].prompt, "跑一遍测试");
    assert_eq!(fires[0].cli.as_deref(), Some("claude"));
}

#[test]
fn busy_session_follows_the_overlap_policy() {
    for (policy, expect_fire, expect_status) in [
        (OverlapPolicy::Skip, None, "skipped_busy"),
        (OverlapPolicy::Queue, None, "queued"),
        (OverlapPolicy::NewSession, Some("launch"), "pending"),
    ] {
        let (svc, env) = service();
        let task = session_task(&svc, &env);
        env.status("s1", SessionStatus::Thinking);
        set(
            &svc,
            &task,
            hourly(ScheduleOptions {
                overlap: policy,
                ..Default::default()
            }),
        );
        let fires = svc.tick_schedules_at(local(17, 11, 0), &tz()).unwrap();
        assert_eq!(
            fires.first().map(|fire| fire.action.as_str()),
            expect_fire,
            "{policy:?}"
        );
        let entry = schedule_of(&svc, &task);
        assert_eq!(entry.recent_runs[0].status, expect_status, "{policy:?}");
        if policy == OverlapPolicy::Queue {
            assert!(entry.schedule.queued_for.is_some());
            // 还在忙：继续排着
            assert!(svc
                .tick_schedules_at(local(17, 11, 1), &tz())
                .unwrap()
                .is_empty());
            // 闲下来了：发出去
            env.status("s1", SessionStatus::Idle);
            let fires = svc.tick_schedules_at(local(17, 11, 2), &tz()).unwrap();
            assert_eq!(fires[0].action, "send");
            let entry = schedule_of(&svc, &task);
            assert!(entry.schedule.queued_for.is_none());
            assert_eq!(entry.schedule.run_count, 1);
        }
    }
}

#[test]
fn missed_runs_catch_up_once_or_are_skipped() {
    for (missed, fires_expected) in [(MissedPolicy::CatchUp, 1), (MissedPolicy::Skip, 0)] {
        let (svc, _env) = service();
        let task = manual_task(&svc);
        set(
            &svc,
            &task,
            hourly(ScheduleOptions {
                missed,
                ..Default::default()
            }),
        );
        // 睡了 5 个钟头：多次错过只补一次
        let woke = local(17, 16, 10);
        let fires = svc.tick_schedules_at(woke, &tz()).unwrap();
        assert_eq!(fires.len(), fires_expected, "{missed:?}");
        let entry = schedule_of(&svc, &task);
        let run = &entry.recent_runs[0];
        match missed {
            MissedPolicy::CatchUp => assert_eq!(run.trigger, "catch_up"),
            MissedPolicy::Skip => assert_eq!(run.status, "missed"),
        }
        // 下一次从醒来之后算
        assert!(entry
            .schedule
            .next_run_at
            .as_deref()
            .unwrap()
            .starts_with("2026-12-17T09:00"));
        assert!(svc
            .tick_schedules_at(woke + Duration::seconds(30), &tz())
            .unwrap()
            .is_empty());
    }
}

#[test]
fn max_runs_stop_the_schedule_and_pause_resume_recomputes() {
    let (svc, _env) = service();
    let task = manual_task(&svc);
    let id = set(
        &svc,
        &task,
        hourly(ScheduleOptions {
            max_runs: Some(1),
            ..Default::default()
        }),
    );
    assert_eq!(
        svc.tick_schedules_at(local(17, 11, 0), &tz())
            .unwrap()
            .len(),
        1
    );
    let entry = schedule_of(&svc, &task);
    assert_eq!(entry.schedule.next_run_at, None, "次数用完");

    let (svc, _env) = service();
    let task = manual_task(&svc);
    let id2 = set(&svc, &task, hourly(Default::default()));
    let paused = svc
        .set_schedule_enabled_at(&task, &id2, false, local(17, 10, 10), &tz())
        .unwrap();
    assert!(!paused.schedules[0].schedule.enabled);
    assert_eq!(paused.schedules[0].schedule.next_run_at, None);
    assert!(svc
        .tick_schedules_at(local(17, 12, 0), &tz())
        .unwrap()
        .is_empty());
    let resumed = svc
        .set_schedule_enabled_at(&task, &id2, true, local(17, 13, 20), &tz())
        .unwrap();
    assert!(resumed.schedules[0]
        .schedule
        .next_run_at
        .as_deref()
        .unwrap()
        .starts_with("2026-12-17T06:00"));
    assert!(
        svc.set_schedule_enabled_at(&task, &id, true, local(17, 13, 20), &tz())
            .is_err(),
        "别的卡的定时"
    );
}

#[test]
fn unanswered_fire_is_recorded_as_missed() {
    let (svc, _env) = service();
    let task = manual_task(&svc);
    set(&svc, &task, hourly(Default::default()));
    let fire = svc
        .tick_schedules_at(local(17, 11, 0), &tz())
        .unwrap()
        .remove(0);
    let later = local(17, 11, 0) + Duration::seconds(schedules::PENDING_TIMEOUT_SECONDS + 5);
    svc.tick_schedules_at(later, &tz()).unwrap();
    let entry = schedule_of(&svc, &task);
    let run = entry
        .recent_runs
        .iter()
        .find(|run| run.id == fire.run_id)
        .unwrap();
    assert_eq!(run.status, "missed");
    // 已经定论：迟到的回报不改
    svc.report_schedule_run(&fire.run_id, "sent", None, None)
        .unwrap();
    let entry = schedule_of(&svc, &task);
    assert_eq!(
        entry
            .recent_runs
            .iter()
            .find(|run| run.id == fire.run_id)
            .unwrap()
            .status,
        "missed"
    );
}

#[test]
fn failed_report_lands_on_the_timeline() {
    let (svc, _env) = service();
    let task = manual_task(&svc);
    set(&svc, &task, hourly(Default::default()));
    let fire = svc
        .tick_schedules_at(local(17, 11, 0), &tz())
        .unwrap()
        .remove(0);
    svc.report_schedule_run(&fire.run_id, "failed", None, Some("no workspace".into()))
        .unwrap();
    let thread = svc.get_thread(&task).unwrap().unwrap();
    let last = thread.timeline.last().unwrap();
    assert_eq!(last.code.as_deref(), Some("schedule_failed"));
    assert_eq!(last.text, "no workspace");
}

#[test]
fn deleting_or_merging_a_task_carries_its_schedules() {
    let (svc, _env) = service();
    let a = manual_task(&svc);
    let b = manual_task(&svc);
    set(&svc, &a, hourly(Default::default()));
    svc.tick_schedules_at(local(17, 11, 0), &tz()).unwrap();
    let merged = svc.merge_tasks(&a, &b).unwrap();
    assert_eq!(merged.schedules.len(), 1);
    assert_eq!(merged.schedules[0].schedule.task_id, b);
    assert_eq!(merged.schedules[0].recent_runs.len(), 1);

    assert!(svc.delete_task(&b).unwrap());
    assert!(svc.repo.list_schedules().unwrap().is_empty());
    assert!(svc.repo.list_schedule_runs().unwrap().is_empty());
}

#[test]
fn delete_and_clear_schedules() {
    let (svc, _env) = service();
    let task = manual_task(&svc);
    let first = set(&svc, &task, hourly(Default::default()));
    set(&svc, &task, hourly(Default::default()));
    let thread = svc.delete_schedule(&task, &first).unwrap();
    assert_eq!(thread.schedules.len(), 1);
    let thread = svc.clear_schedules(&task).unwrap();
    assert!(thread.schedules.is_empty());
    assert!(svc.list_threads(&all()).unwrap()[0].schedules.is_empty());
}

#[test]
fn run_now_fires_without_touching_the_next_run() {
    let (svc, _env) = service();
    let capture = Arc::new(Capture::default());
    svc.set_emitter(capture.clone());
    let task = manual_task(&svc);
    let id = set(&svc, &task, hourly(Default::default()));
    let before = schedule_of(&svc, &task).schedule.next_run_at;
    let thread = svc.run_schedule_now(&task, &id).unwrap();
    assert_eq!(thread.schedules[0].schedule.next_run_at, before);
    assert_eq!(
        thread.schedules[0].schedule.run_count, 0,
        "立即运行不计次数"
    );
    assert_eq!(thread.schedules[0].recent_runs[0].trigger, "manual");
    assert_eq!(capture.fires().len(), 1);
}

#[test]
fn preview_lists_next_three_and_validates() {
    let now = tz().with_ymd_and_hms(2026, 12, 17, 10, 7, 0).unwrap();
    let preview = schedules::preview_schedule_in(
        &ScheduleRule::Cron {
            expr: "*/20 * * * *".into(),
        },
        &ScheduleOptions::default(),
        3,
        &now,
    )
    .unwrap();
    assert_eq!(preview.summary, "cron */20 * * * *");
    assert_eq!(preview.next.len(), 3);
    assert!(preview.next[0].starts_with("2026-12-17T02:20"));
    assert!(schedules::preview_schedule_in(
        &ScheduleRule::Cron { expr: "bad".into() },
        &ScheduleOptions::default(),
        3,
        &now
    )
    .is_err());
}
