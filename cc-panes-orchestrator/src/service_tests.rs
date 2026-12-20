use super::*;
use crate::remote_access::GuestCaller;

/// rmcp 交给工具的 `Extensions`：里面是 HTTP 请求的 `Parts`（含中间件插入的扩展）。
fn tool_extensions(uri: &str, guest: Option<GuestCaller>) -> Extensions {
    let mut request = http::Request::builder().uri(uri).body(()).unwrap();
    if let Some(guest) = guest {
        request.extensions_mut().insert(guest);
    }
    let (parts, ()) = request.into_parts();
    let mut extensions = Extensions::new();
    extensions.insert(parts);
    extensions
}

fn guest() -> GuestCaller {
    GuestCaller {
        device_id: "dev".into(),
        launch_id: "granted-launch".into(),
        label: "Win PC".into(),
    }
}

#[test]
fn launch_id_comes_from_the_url_for_master_callers() {
    let extensions = tool_extensions("/mcp?token=t&launchId=local-launch", None);
    assert_eq!(
        caller_launch_id_from_extensions(&extensions).as_deref(),
        Some("local-launch")
    );
    assert!(caller_guest_from_extensions(&extensions).is_none());
}

#[test]
fn guest_grant_overrides_any_launch_id_in_the_url() {
    let spoofed = tool_extensions(
        "/mcp?token=t&launchId=someone-else&acpChatId=bot-x",
        Some(guest()),
    );
    assert_eq!(
        caller_launch_id_from_extensions(&spoofed).as_deref(),
        Some("granted-launch")
    );
    assert!(caller_bot_from_extensions(&spoofed).is_none());
    assert!(dispatch_attribution::caller_chat_id_from_extensions(&spoofed).is_none());

    let bare = tool_extensions("/mcp", Some(guest()));
    assert_eq!(
        caller_launch_id_from_extensions(&bare).as_deref(),
        Some("granted-launch")
    );
    assert_eq!(caller_guest_from_extensions(&bare), Some(guest()));
}

#[test]
fn remote_sender_label_names_the_grant_when_no_local_tab_matches() {
    let guest = guest();
    assert_eq!(
        tab_messaging::caller_sender_label(None, Some("granted-launch"), None, Some(&guest)),
        "Win PC (remote) · launchId=granted-launch"
    );
    let unnamed = GuestCaller {
        label: " ] ".into(),
        ..guest.clone()
    };
    assert_eq!(
        tab_messaging::caller_sender_label(None, Some("granted-launch"), None, Some(&unnamed)),
        "dev (remote) · launchId=granted-launch"
    );
    assert_eq!(
        tab_messaging::caller_sender_label(None, Some("l"), None, None),
        tab_messaging::sender_label(None, Some("l"), None)
    );
}
