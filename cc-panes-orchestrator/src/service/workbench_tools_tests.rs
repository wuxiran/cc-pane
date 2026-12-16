use super::*;

#[test]
fn pane_index_reads_layout_payload() {
    let payload = json!({
        "currentLayoutId": "l1",
        "layouts": [{
            "id": "l1", "name": "主线",
            "panes": [{ "paneId": "p1", "tabs": [
                { "id": "t1", "sessionId": "s1", "terminalSessionIds": ["s1", "s2"] }
            ]}]
        }]
    });
    let index = pane_index(&payload);
    let pane = index.get("s2").expect("split leaf indexed");
    assert_eq!(pane.layout_name.as_deref(), Some("主线"));
    assert_eq!(pane.pane_id.as_deref(), Some("p1"));
    assert_eq!(pane.tab_id.as_deref(), Some("t1"));
    assert!(index.contains_key("s1"));
}

#[test]
fn parse_states_rejects_unknown_values() {
    assert_eq!(
        parse_states(Some(vec!["needs_you".into()])).unwrap(),
        Some(vec![WorkbenchState::NeedsYou])
    );
    assert!(parse_states(Some(vec!["blocked".into()])).is_err());
    assert_eq!(parse_states(None).unwrap(), None);
}

#[test]
fn create_rate_limit_applies_per_caller() {
    let now = Instant::now();
    let caller = format!("rate-test-{}", uuid::Uuid::new_v4());
    for _ in 0..CREATE_RATE_LIMIT {
        check_create_rate(&caller, now).unwrap();
    }
    assert!(check_create_rate(&caller, now).is_err());
    let other = format!("rate-test-{}", uuid::Uuid::new_v4());
    assert!(check_create_rate(&other, now).is_ok());
}
