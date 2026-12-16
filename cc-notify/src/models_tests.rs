use super::*;

#[test]
fn subscribes_empty_events_means_all() {
    let cfg = ChannelConfig {
        id: "c1".into(),
        channel_type: ChannelType::Dingtalk,
        name: "test".into(),
        url: "https://example.com".into(),
        token: None,
        secret: None,
        chat_id: None,
        events: vec![],
        enabled: true,
        inbound_enabled: false,
        default_bot_id: None,
        inbound_allowed_user_ids: vec![],
    };
    assert!(cfg.subscribes("turn_end"));
    assert!(cfg.subscribes("anything"));
}

#[test]
fn subscribes_filters_by_kind() {
    let cfg = ChannelConfig {
        id: "c1".into(),
        channel_type: ChannelType::Lark,
        name: "test".into(),
        url: "https://example.com".into(),
        token: None,
        secret: None,
        chat_id: None,
        events: vec!["error".into(), "waiting_input".into()],
        enabled: true,
        inbound_enabled: false,
        default_bot_id: None,
        inbound_allowed_user_ids: vec![],
    };
    assert!(cfg.subscribes("error"));
    assert!(!cfg.subscribes("turn_end"));
}

#[test]
fn channel_config_deserializes_without_new_fields() {
    // 旧落盘配置没有 secret/events 字段，必须能反序列化
    let json = r#"{
            "id": "c1", "channelType": "dingtalk", "name": "n",
            "url": "https://example.com", "enabled": true
        }"#;
    let cfg: ChannelConfig = serde_json::from_str(json).expect("deserialize");
    assert!(cfg.events.is_empty());
    assert!(cfg.secret.is_none());
}
