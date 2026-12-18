use super::*;
use cc_panes_core::models::workbench::CreateWorkbenchTaskRequest;
use cc_panes_core::repository::{Database, WorkbenchRepository};
use cc_panes_core::services::workbench::{state::LiveSessionStatus, SessionContext};
use cc_panes_core::services::{WorkbenchEnvironment, WorkbenchService};
use std::collections::HashMap;
use std::sync::Arc;

struct NoSessions;

impl WorkbenchEnvironment for NoSessions {
    fn session_context(&self, _session_id: &str) -> Option<SessionContext> {
        None
    }
    fn live_statuses(&self) -> HashMap<String, LiveSessionStatus> {
        HashMap::new()
    }
}

fn scheduled_thread() -> cc_panes_core::models::workbench::TaskThread {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = Arc::new(Database::new(dir.path().join("data.db")).expect("db"));
    let svc = WorkbenchService::new(WorkbenchRepository::new(db), Arc::new(NoSessions));
    let task = svc
        .create_task(CreateWorkbenchTaskRequest {
            title: "巡检".into(),
            project_path: "/repo/a".into(),
            ..Default::default()
        })
        .unwrap();
    svc.set_schedule(
        &task.id,
        SetWorkbenchScheduleRequest {
            id: None,
            rule: parse_rule(Some(json!({
                "kind": "interval", "every": 30, "unit": "minutes", "days": [1, 2, 3, 4, 5]
            })))
            .unwrap(),
            options: parse_options(Some(json!({
                "window": { "start": "09:00", "end": "18:00" }, "overlap": "queue"
            })))
            .unwrap(),
            prompt: Some("看看有没有新报错".into()),
            enabled: None,
        },
    )
    .unwrap()
}

#[test]
fn brief_and_full_outputs_include_schedules() {
    let thread = scheduled_thread();
    let brief = super::super::workbench_tools::brief(&thread);
    let entry = &brief["schedules"][0];
    assert_eq!(entry["summary"], "工作日 每 30 分钟 · 09:00–18:00");
    assert_eq!(entry["rule"]["kind"], "interval");
    assert_eq!(entry["options"]["overlap"], "queue");
    assert_eq!(entry["enabled"], true);
    assert!(entry["nextRunAt"].is_string());
    assert!(entry["lastRuns"].as_array().unwrap().is_empty());

    let full = serde_json::to_value(&thread).unwrap();
    assert_eq!(full["schedules"][0]["prompt"], "看看有没有新报错");
    assert_eq!(
        full["schedules"][0]["summary"],
        "工作日 每 30 分钟 · 09:00–18:00"
    );
}

#[test]
fn params_reject_bad_rules_and_missing_ids() {
    assert!(parse_rule(None).is_err());
    assert!(parse_rule(Some(json!({ "kind": "hourly" }))).is_err());
    assert!(parse_options(Some(json!({ "overlap": "sometimes" }))).is_err());
    assert_eq!(parse_options(None).unwrap(), ScheduleOptions::default());
    assert!(require_id(None, "pause").is_err());
    assert_eq!(require_id(Some("ws-1".into()), "pause").unwrap(), "ws-1");
}
