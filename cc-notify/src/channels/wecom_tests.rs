use super::*;
use crate::models::ChannelType;

#[test]
fn build_wecom_markdown() {
    let cfg = ChannelConfig {
        id: "c1".into(),
        channel_type: ChannelType::Wecom,
        name: "test".into(),
        url: "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=xyz".into(),
        token: None,
        secret: None,
        chat_id: None,
        events: vec![],
        enabled: true,
        inbound_enabled: false,
        default_bot_id: None,
        inbound_allowed_user_ids: vec![],
    };
    let payload = NotifyPayload {
        kind: "error".into(),
        title: "❗ Error".into(),
        body: "Error: api_error".into(),
        workspace_name: None,
        project_name: Some("cc-panes".into()),
        project_path: None,
        session_id: None,
        timestamp: "2026-01-01T00:00:00Z".into(),
    };
    let req = build(&cfg, &payload).unwrap();
    assert_eq!(req.url, cfg.url);
    assert_eq!(req.body["msgtype"], "markdown");
    let content = req.body["markdown"]["content"].as_str().unwrap();
    assert!(content.contains("❗ Error"));
    assert!(content.contains("cc-panes"));
}
