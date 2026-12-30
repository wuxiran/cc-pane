use super::super::tab_messaging::parse_tab_locations;
use super::*;
use cc_panes_core::repository::{Database, TabScheduleRepository};
use std::sync::Arc;

fn service() -> TabScheduleService {
    let db = Arc::new(Database::new_fallback().expect("db"));
    TabScheduleService::new(TabScheduleRepository::new(db))
}

fn location(content_type: &str) -> TabLocation {
    let json = json!({"layouts": [{"id": "l1", "panes": [{"paneId": "p1", "tabs": [{
        "id": "tab-1", "title": "修 bug", "contentType": content_type,
        "sessionId": "s1", "projectPath": "/repo", "cliTool": "claude",
    }]}]}]});
    parse_tab_locations(&json.to_string()).unwrap().remove(0)
}

fn params(value: Value) -> McpTabScheduleParams {
    serde_json::from_value(value).unwrap()
}

fn half_hourly() -> Value {
    json!({"prompt": "看 CI", "rule": {"kind": "interval", "every": 30, "unit": "minutes"}})
}

#[test]
fn creates_lists_edits_and_deletes() {
    let svc = service();
    let tab = location("terminal");
    let made = apply(&svc, "set", params(half_hourly()), Some(&tab)).unwrap();
    let id = made["schedule"]["id"].as_str().unwrap().to_string();
    assert_eq!(made["schedule"]["tabId"], "tab-1");
    assert_eq!(made["schedule"]["summary"], "每 30 分钟");
    let stored = svc.get(&id).unwrap().schedule;
    assert_eq!(stored.created_by, "agent");
    assert_eq!(stored.session_id.as_deref(), Some("s1"));

    // 只改 prompt：规则不动
    let edited = apply(
        &svc,
        "set",
        params(json!({"scheduleId": id, "prompt": "换一句"})),
        None,
    )
    .unwrap();
    assert_eq!(edited["schedule"]["prompt"], "换一句");
    assert_eq!(edited["schedule"]["rule"]["every"], 30);

    let with_id = || params(json!({"scheduleId": id}));
    let paused = apply(&svc, "pause", with_id(), None).unwrap();
    assert_eq!(paused["schedule"]["enabled"], false);
    apply(&svc, "resume", with_id(), None).unwrap();
    apply(&svc, "run", with_id(), None).unwrap();
    assert!(svc.get(&id).unwrap().schedule.run_requested_at.is_some());
    let list = apply(&svc, "list", params(json!({})), Some(&tab)).unwrap();
    assert_eq!(list["schedules"].as_array().unwrap().len(), 1);
    apply(&svc, "delete", with_id(), None).unwrap();
    let list = apply(&svc, "list", params(json!({})), None).unwrap();
    assert!(list["schedules"].as_array().unwrap().is_empty());
}

#[test]
fn chat_tabs_are_supported_and_other_tabs_refused() {
    let svc = service();
    let made = apply(
        &svc,
        "set",
        params(half_hourly()),
        Some(&location("agent-chat")),
    )
    .unwrap();
    let id = made["schedule"]["id"].as_str().unwrap();
    assert_eq!(svc.get(id).unwrap().schedule.tab_kind, TabKind::AgentChat);
    let error = apply(
        &svc,
        "set",
        params(half_hourly()),
        Some(&location("browser")),
    )
    .unwrap_err();
    assert!(error.contains("browser"), "{error}");
}

#[test]
fn missing_or_bad_input_is_explained() {
    let svc = service();
    let tab = location("terminal");
    let fail =
        |action: &str, value: Value| apply(&svc, action, params(value), Some(&tab)).unwrap_err();
    assert!(fail("set", json!({"prompt": "x"})).contains("rule"));
    assert!(fail(
        "set",
        json!({"rule": {"kind": "daily", "times": ["09:00"]}})
    )
    .contains("prompt"));
    assert!(fail("set", json!({"prompt": "x", "rule": {"kind": "nope"}})).contains("rule 无效"));
    assert!(fail("pause", json!({})).contains("scheduleId"));
    assert!(fail("explode", json!({})).contains("未知 action"));
}
