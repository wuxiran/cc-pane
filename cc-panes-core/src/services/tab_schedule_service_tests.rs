use super::*;
use crate::models::tab_schedule::TabKind;
use crate::models::workbench_schedule::{IntervalUnit, MissedPolicy};
use crate::repository::Database;
use chrono::FixedOffset;
use serde_json::{json, Value};

#[derive(Default)]
struct Capture(Mutex<Vec<(String, Value)>>);

impl EventEmitter for Capture {
    fn emit(&self, event: &str, payload: Value) -> anyhow::Result<()> {
        self.0.lock().unwrap().push((event.to_string(), payload));
        Ok(())
    }
}

impl Capture {
    fn count(&self, event: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == event)
            .count()
    }
}

fn tz() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).unwrap()
}

fn local(h: u32, mi: u32, s: u32) -> DateTime<Utc> {
    tz().with_ymd_and_hms(2026, 12, 17, h, mi, s)
        .unwrap()
        .with_timezone(&Utc)
}

fn shared() -> (TabScheduleService, TabScheduleService) {
    let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
    (
        TabScheduleService::new(TabScheduleRepository::new(db.clone())),
        TabScheduleService::new(TabScheduleRepository::new(db)),
    )
}

fn hourly(tab: &str) -> SetTabScheduleRequest {
    SetTabScheduleRequest {
        tab_id: Some(tab.into()),
        session_id: None,
        tab_title: Some("修 bug".into()),
        tab_kind: None,
        pane_id: None,
        project_path: None,
        cli_tool: Some("claude".into()),
        name: None,
        prompt: "检查 CI".into(),
        rule: ScheduleRule::Interval {
            every: 1,
            unit: IntervalUnit::Hours,
            days: vec![],
        },
        options: ScheduleOptions::default(),
        enabled: None,
    }
}

fn add(svc: &TabScheduleService, request: SetTabScheduleRequest) -> String {
    svc.create_at(request, "user", local(10, 5, 0), &tz())
        .unwrap()
        .schedule
        .id
}

fn fire(svc: &TabScheduleService, now: DateTime<Utc>) -> Vec<TabScheduleFire> {
    svc.tick_at(now, &tz()).unwrap()
}

fn report(svc: &TabScheduleService, run: &str, status: &str, now: DateTime<Utc>) {
    svc.report_at(run, status, Some("s1".into()), None, now, &tz())
        .unwrap();
}

fn code(error: AppError) -> String {
    error.code().unwrap_or_default().to_string()
}

#[test]
fn contract_shape_is_flat_camel_case_and_hides_internals() {
    let (svc, _) = shared();
    let id = add(&svc, hourly("t1"));
    let value = serde_json::to_value(svc.get(&id).unwrap()).unwrap();
    assert_eq!(value["tabId"], "t1");
    assert_eq!(value["tabKind"], "terminal");
    assert_eq!(value["rule"]["kind"], "interval");
    assert_eq!(value["options"]["overlap"], "skip");
    assert_eq!(value["nextRunAt"], stamp(local(11, 0, 0)));
    assert_eq!(value["active"], true);
    assert_eq!(value["summary"], "每 1 小时");
    assert_eq!(value["recentRuns"], json!([]));
    assert!(value.get("deletedAt").is_none() && value.get("anchorAt").is_none());
}

#[test]
fn bad_requests_are_rejected() {
    let (svc, _) = shared();
    let create = |request| svc.create_at(request, "user", local(10, 5, 0), &tz());
    let mut empty = hourly("t1");
    empty.prompt = " \u{1b}\r ".into();
    assert_eq!(code(create(empty).unwrap_err()), "TAB_SCHEDULE_INVALID");
    let mut new_session = hourly("t1");
    new_session.options.overlap = OverlapPolicy::NewSession;
    assert_eq!(
        code(create(new_session).unwrap_err()),
        "TAB_SCHEDULE_INVALID"
    );
    let mut past = hourly("t1");
    past.rule = ScheduleRule::Once {
        at: "2026-12-01T09:00".into(),
    };
    assert_eq!(code(create(past).unwrap_err()), "TAB_SCHEDULE_NEVER_FIRES");
    assert_eq!(code(create(hourly(" ")).unwrap_err()), "TAB_NOT_FOUND");
    for _ in 0..MAX_SCHEDULES_PER_TAB {
        create(hourly("t1")).unwrap();
    }
    assert_eq!(
        code(create(hourly("t1")).unwrap_err()),
        "TAB_SCHEDULE_LIMIT"
    );
    create(hourly("t2")).unwrap();
}

#[test]
fn due_schedule_fires_once_and_counts_only_after_sent() {
    let (svc, _) = shared();
    let capture = Arc::new(Capture::default());
    svc.set_emitter(capture.clone());
    let mut request = hourly("chat-1");
    request.tab_kind = Some(TabKind::AgentChat);
    let id = add(&svc, request);
    assert!(fire(&svc, local(10, 59, 50)).is_empty());
    let fires = fire(&svc, local(11, 0, 5));
    assert_eq!(fires.len(), 1);
    assert_eq!(fires[0].tab_id, "chat-1");
    assert_eq!(fires[0].tab_kind, TabKind::AgentChat);
    assert_eq!(capture.count(TAB_SCHEDULE_FIRE_EVENT), 1);
    assert!(fire(&svc, local(11, 0, 15)).is_empty(), "已经在途");
    assert_eq!(svc.get(&id).unwrap().schedule.run_count, 0);

    report(&svc, &fires[0].run_id, "sent", local(11, 0, 16));
    let view = svc.get(&id).unwrap();
    assert_eq!(view.schedule.run_count, 1);
    assert_eq!(view.schedule.session_id.as_deref(), Some("s1"));
    assert_eq!(view.schedule.next_run_at, Some(stamp(local(12, 0, 0))));
    assert_eq!(view.recent_runs[0].status, "sent");
    assert_eq!(view.recent_runs[0].trigger, "schedule");
}

#[test]
fn busy_skips_or_queues_by_policy() {
    let (svc, _) = shared();
    let skip = add(&svc, hourly("t1"));
    let mut request = hourly("t2");
    request.options.overlap = OverlapPolicy::Queue;
    let queue = add(&svc, request);
    for run in fire(&svc, local(11, 0, 5)) {
        report(&svc, &run.run_id, "busy", local(11, 0, 6));
    }
    assert_eq!(
        svc.get(&skip).unwrap().recent_runs[0].status,
        "skipped_busy"
    );
    assert_eq!(svc.get(&queue).unwrap().recent_runs[0].status, "queued");

    let again = fire(&svc, local(11, 0, 15));
    assert_eq!(again.len(), 1, "只有排队的再试");
    assert_eq!(again[0].schedule_id, queue);
    report(&svc, &again[0].run_id, "sent", local(11, 0, 16));
    let view = svc.get(&queue).unwrap();
    assert_eq!(view.schedule.queued_for, None);
    assert_eq!(view.recent_runs.len(), 1, "沿用同一条运行记录");
    assert!(fire(&svc, local(11, 0, 25)).is_empty());
}

#[test]
fn queued_past_the_next_due_time_sends_only_once() {
    let (svc, _) = shared();
    let mut request = hourly("t1");
    request.options.overlap = OverlapPolicy::Queue;
    let id = add(&svc, request);
    let first = fire(&svc, local(11, 0, 5));
    report(&svc, &first[0].run_id, "busy", local(11, 0, 6));
    let second = fire(&svc, local(12, 0, 5));
    assert_eq!(second[0].run_id, first[0].run_id);
    report(&svc, &second[0].run_id, "sent", local(12, 0, 6));
    assert!(fire(&svc, local(12, 0, 15)).is_empty());
    assert_eq!(
        svc.get(&id).unwrap().schedule.next_run_at,
        Some(stamp(local(13, 0, 0)))
    );
}

#[test]
fn a_one_off_waits_for_a_busy_tab_and_then_is_done() {
    let (svc, _) = shared();
    let mut request = hourly("t1");
    request.rule = ScheduleRule::Once {
        at: "2026-12-17T10:30".into(),
    };
    let id = add(&svc, request);
    let run = fire(&svc, local(10, 30, 1));
    report(&svc, &run[0].run_id, "busy", local(10, 30, 2));
    assert!(svc.get(&id).unwrap().active, "还在排队");
    let run = fire(&svc, local(10, 30, 11));
    report(&svc, &run[0].run_id, "sent", local(10, 30, 12));
    assert!(!svc.get(&id).unwrap().active);
}

#[test]
fn missed_policy_and_max_runs() {
    let (svc, _) = shared();
    let mut skip = hourly("t1");
    skip.options.missed = MissedPolicy::Skip;
    let skip = add(&svc, skip);
    let mut limited = hourly("t2");
    limited.options.max_runs = Some(1);
    let limited = add(&svc, limited);
    let fires = fire(&svc, local(15, 30, 0));
    assert_eq!(fires.len(), 1, "多次错过只补一次");
    assert_eq!(fires[0].schedule_id, limited);
    let missed = svc.get(&skip).unwrap();
    assert_eq!(missed.recent_runs[0].status, "missed");
    assert_eq!(missed.schedule.next_run_at, Some(stamp(local(16, 0, 0))));
    report(&svc, &fires[0].run_id, "sent", local(15, 30, 1));
    let done = svc.get(&limited).unwrap();
    assert_eq!(done.recent_runs[0].trigger, "catch_up");
    assert!(!done.active, "次数用完");
}

#[test]
fn unanswered_run_expires_but_a_late_sent_is_still_recorded() {
    let (svc, _) = shared();
    let id = add(&svc, hourly("t1"));
    let run = fire(&svc, local(11, 0, 0));
    fire(&svc, local(11, 1, 5));
    assert_eq!(svc.get(&id).unwrap().recent_runs[0].status, "missed");
    report(&svc, &run[0].run_id, "failed", local(11, 1, 6));
    assert_eq!(svc.get(&id).unwrap().recent_runs[0].status, "missed");
    report(&svc, &run[0].run_id, "sent", local(11, 1, 7));
    let view = svc.get(&id).unwrap();
    assert_eq!(view.recent_runs[0].status, "sent");
    assert_eq!(view.schedule.run_count, 1);
}

#[test]
fn closing_the_tab_stops_schedules_and_reopening_restores_them_under_the_new_id() {
    let (svc, _) = shared();
    let id = add(&svc, hourly("t1"));
    let mut paused = hourly("t1");
    paused.enabled = Some(false);
    add(&svc, paused);
    let other = add(&svc, hourly("t2"));

    let stopped = svc.tabs_closed(&["t1".into()]).unwrap();
    assert_eq!(stopped.len(), 1, "暂停的不算被停下");
    assert_eq!(stopped[0].id, id);
    let fires = fire(&svc, local(11, 0, 5));
    assert_eq!(fires.len(), 1);
    assert_eq!(fires[0].schedule_id, other);
    assert_eq!(code(svc.run_now(&id).unwrap_err()), "TAB_NOT_FOUND");

    assert_eq!(
        svc.tab_reopened_at("t1", "t9", local(14, 20, 0), &tz())
            .unwrap(),
        2
    );
    let view = svc.get(&id).unwrap();
    assert_eq!(view.schedule.tab_id, "t9");
    assert_eq!(
        view.schedule.next_run_at,
        Some(stamp(local(15, 0, 0))),
        "关着的时候错过的不补"
    );
    assert!(view.active);
}

#[test]
fn manual_run_works_while_paused_and_does_not_use_up_runs() {
    let (svc, _) = shared();
    let mut request = hourly("t1");
    request.enabled = Some(false);
    let id = add(&svc, request);
    assert!(svc
        .run_now(&id)
        .unwrap()
        .schedule
        .run_requested_at
        .is_some());
    let run = fire(&svc, local(10, 10, 0));
    assert_eq!(run.len(), 1);
    report(&svc, &run[0].run_id, "sent", local(10, 10, 1));
    let view = svc.get(&id).unwrap();
    assert_eq!(view.recent_runs[0].trigger, "manual");
    assert_eq!(view.schedule.run_count, 0);
    assert!(fire(&svc, local(10, 10, 10)).is_empty());
}

#[test]
fn update_keeps_the_target_and_pause_resume_recomputes() {
    let (svc, _) = shared();
    let id = add(&svc, hourly("t1"));
    let mut request = hourly("somewhere-else");
    request.prompt = "换一句".into();
    request.rule = ScheduleRule::Daily {
        times: vec!["18:00".into()],
    };
    let view = svc.update_at(&id, request, local(10, 6, 0), &tz()).unwrap();
    assert_eq!(view.schedule.tab_id, "t1");
    assert_eq!(view.schedule.prompt, "换一句");
    assert_eq!(view.schedule.next_run_at, Some(stamp(local(18, 0, 0))));
    let paused = svc
        .set_enabled_at(&id, false, local(10, 7, 0), &tz())
        .unwrap();
    assert!(!paused.active && paused.schedule.next_run_at.is_none());
    assert!(
        svc.set_enabled_at(&id, true, local(10, 8, 0), &tz())
            .unwrap()
            .active
    );
}

#[test]
fn delete_hides_it_and_old_rows_are_purged() {
    let (svc, _) = shared();
    let id = add(&svc, hourly("t1"));
    svc.delete(&id).unwrap();
    assert!(svc.list(None, None).unwrap().is_empty());
    assert_eq!(code(svc.get(&id).unwrap_err()), "TAB_SCHEDULE_NOT_FOUND");
    assert!(svc.repo.get(&id).unwrap().is_some(), "软删除，行还在");
    fire(&svc, Utc::now() + Duration::days(RETENTION_DAYS + 1));
    assert!(svc.repo.get(&id).unwrap().is_none());
}

#[test]
fn changes_from_another_process_are_announced_on_the_next_tick() {
    let (desktop, daemon) = shared();
    let capture = Arc::new(Capture::default());
    desktop.set_emitter(capture.clone());
    fire(&desktop, local(10, 0, 0));
    assert_eq!(capture.count(TAB_SCHEDULES_CHANGED_EVENT), 0);
    let id = add(&daemon, hourly("t1"));
    fire(&desktop, local(10, 6, 0));
    assert_eq!(capture.count(TAB_SCHEDULES_CHANGED_EVENT), 1);
    fire(&desktop, local(10, 6, 10));
    assert_eq!(capture.count(TAB_SCHEDULES_CHANGED_EVENT), 1);
    daemon.delete(&id).unwrap();
    fire(&desktop, local(10, 6, 20));
    assert_eq!(capture.count(TAB_SCHEDULES_CHANGED_EVENT), 2);
}

#[test]
fn list_filters_by_tab_or_session() {
    let (svc, _) = shared();
    add(&svc, hourly("t1"));
    let mut request = hourly("t2");
    request.session_id = Some("s2".into());
    add(&svc, request);
    assert_eq!(svc.list(Some("t1"), None).unwrap().len(), 1);
    assert_eq!(svc.list(None, Some("s2")).unwrap().len(), 1);
    assert_eq!(svc.list(Some("t1"), Some("s2")).unwrap().len(), 2);
    assert!(svc.list(None, Some("nope")).unwrap().is_empty());
}
