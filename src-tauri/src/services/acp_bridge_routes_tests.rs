use super::*;

#[test]
fn window_reply_maps_to_http() {
    assert_eq!(
        switch_reply(r#"{"ok":true,"tabId":"t"}"#).status(),
        StatusCode::OK
    );
    assert_eq!(
        switch_reply(r#"{"ok":false,"code":"NO_CONVERSATION","message":"x"}"#).status(),
        StatusCode::CONFLICT
    );
    assert_eq!(switch_reply("oops").status(), StatusCode::BAD_GATEWAY);
}

/// 窗口带回的新会话 id 要原样交给手机：手机靠它判断新会话是不是一启动就退出了。
#[tokio::test]
async fn window_reply_keeps_the_new_session_id() {
    let response = switch_reply(r#"{"ok":true,"tabId":"t","resumeId":"r","sessionId":"s-new"}"#);
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["sessionId"], "s-new");
    assert_eq!(body["resumeId"], "r");
}
