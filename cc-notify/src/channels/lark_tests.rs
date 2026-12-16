use super::*;
use crate::models::ChannelType;

fn test_config(secret: Option<&str>) -> ChannelConfig {
    ChannelConfig {
        id: "c1".into(),
        channel_type: ChannelType::Lark,
        name: "test".into(),
        url: "https://open.feishu.cn/open-apis/bot/v2/hook/abc".into(),
        token: None,
        secret: secret.map(String::from),
        chat_id: None,
        events: vec![],
        enabled: true,
        inbound_enabled: false,
        default_bot_id: None,
        inbound_allowed_user_ids: vec![],
    }
}

fn test_payload(kind: &str) -> NotifyPayload {
    NotifyPayload {
        kind: kind.into(),
        title: "t".into(),
        body: "b".into(),
        workspace_name: None,
        project_name: None,
        project_path: None,
        session_id: None,
        timestamp: "2026-01-01T00:00:00Z".into(),
    }
}

#[test]
fn build_maps_kind_to_header_color() {
    let req = build(&test_config(None), &test_payload("error"), 0).unwrap();
    assert_eq!(req.body["card"]["header"]["template"], "red");
    let req = build(&test_config(None), &test_payload("waiting_input"), 0).unwrap();
    assert_eq!(req.body["card"]["header"]["template"], "orange");
    let req = build(&test_config(None), &test_payload("turn_end"), 0).unwrap();
    assert_eq!(req.body["card"]["header"]["template"], "blue");
    assert!(req.body.get("sign").is_none());
}

#[test]
fn build_with_secret_signs_body() {
    // 固定输入的签名向量：与独立参考实现（Python hmac，key=ts\nsecret，data 为空）核对
    let req = build(
        &test_config(Some("larksecret")),
        &test_payload("turn_end"),
        1_700_000_000_000,
    )
    .unwrap();
    assert_eq!(req.body["timestamp"], "1700000000");
    assert_eq!(
        req.body["sign"],
        "9tAorv8A/4Mb2NzIxVauBMTDHC2MjRxDs/a0kZWnTWE="
    );
}
