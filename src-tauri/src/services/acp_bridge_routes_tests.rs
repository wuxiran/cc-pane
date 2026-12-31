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
