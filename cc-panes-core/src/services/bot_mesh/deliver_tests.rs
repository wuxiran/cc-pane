use super::*;

#[test]
fn remote_origins() {
    assert!(is_remote_origin("device:mac"));
    assert!(is_remote_origin("mobile"));
    assert!(!is_remote_origin("desktop"));
    assert!(!is_remote_origin("bot:x"));
}

#[test]
fn phone_body_without_trace_or_hops_parses() {
    let parsed =
        parse_inbound(json!({"text": "hi", "promptId": "p1", "from": {"device": "iPhone"}}))
            .unwrap();
    assert_eq!(parsed.prompt_id.as_deref(), Some("p1"));
    assert!(parsed.trace_id.is_none());
    assert!(parsed.hops.is_none());
    assert!(parsed.relay.is_none());
    assert_eq!(parsed.from.device.as_deref(), Some("iPhone"));
    assert!(parse_inbound(json!({"from": {}})).is_err());
}

#[test]
fn relay_parses_and_local_origins_are_dropped() {
    let parsed = parse_inbound(json!({
        "text": "hi",
        "relay": {"origin": "mobile", "policy": "ask_origin"}
    }))
    .unwrap();
    let relay = parsed.relay.unwrap();
    assert_eq!(relay.origin, "mobile");
    assert_eq!(relay.policy, Some(RemotePolicy::AskOrigin));
    assert!(sanitize_relay(Some(MeshRelay {
        origin: "desktop".into(),
        ..Default::default()
    }))
    .is_none());
}

#[test]
fn inbound_keys_are_scoped_by_bot() {
    assert_ne!(inbound_key("a", "p"), inbound_key("b", "p"));
    assert_eq!(inbound_key("a", "p"), inbound_key("a", "p"));
}

#[test]
fn ack_omits_duplicate_when_false() {
    let ack = DeliverAck {
        chat_id: "bot-a".into(),
        prompt_id: "p".into(),
        trace_id: "t".into(),
        hops: 0,
        policy: Some(RemotePolicy::AskOrigin),
        duplicate: false,
    };
    let value = serde_json::to_value(ack).unwrap();
    assert!(value.get("duplicate").is_none());
    assert_eq!(value["policy"], "ask_origin");
    assert_eq!(value["chatId"], "bot-a");
}
