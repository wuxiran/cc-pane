use super::{
    browser_click_params, browser_evaluate_params, browser_webview_label, decode_cdp_screenshot,
    save_browser_screenshot, truncate_cdp_result, BrowserBounds, BrowserOpenTabEvent,
    BrowserTabManager, CDP_SPIKE_METHODS,
};

#[test]
fn logical_bounds_keep_css_pixel_values_for_dpi_scaling() {
    let bounds = BrowserBounds::try_new(12.5, 48.0, 900.25, 640.5).unwrap();

    assert_eq!(bounds.x, 12.5);
    assert_eq!(bounds.y, 48.0);
    assert_eq!(bounds.width, 900.25);
    assert_eq!(bounds.height, 640.5);
}

#[test]
fn bounds_reject_non_finite_and_empty_regions() {
    assert!(BrowserBounds::try_new(f64::NAN, 0.0, 100.0, 100.0).is_err());
    assert!(BrowserBounds::try_new(0.0, 0.0, 0.0, 100.0).is_err());
    assert!(BrowserBounds::try_new(0.0, 0.0, 100.0, -1.0).is_err());
}

#[test]
fn webview_labels_are_stable_isolated_and_tauri_safe() {
    let first = browser_webview_label("tab-123");
    let same = browser_webview_label("tab-123");
    let other = browser_webview_label("tab/456:unsafe");

    assert_eq!(first, same);
    assert_ne!(first, other);
    assert!(first.starts_with("browser-"));
    assert!(other
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-'));
    assert!(other.len() <= 64);
}

#[test]
fn spike_probes_cover_runtime_evaluate_and_page_screenshot() {
    assert_eq!(
        CDP_SPIKE_METHODS,
        ["Runtime.evaluate", "Page.captureScreenshot"]
    );
}

#[test]
fn cdp_results_are_truncated_on_utf8_boundaries() {
    let result = truncate_cdp_result("abc中文defghijklmnop", 20);

    assert_eq!(result, "abc中...[truncated]");
    assert!(result.len() <= 20);
    assert!(result.is_char_boundary(result.len()));
}

#[test]
fn cdp_screenshot_requires_png_payload() {
    let png = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        [137, 80, 78, 71, 13, 10, 26, 10, 0],
    );

    assert_eq!(
        decode_cdp_screenshot(&serde_json::json!({ "data": png }).to_string()).unwrap(),
        [137, 80, 78, 71, 13, 10, 26, 10, 0]
    );
    assert!(decode_cdp_screenshot(r#"{"data":"bm90LXBuZw=="}"#).is_err());
    assert!(decode_cdp_screenshot(r#"{"missing":"data"}"#).is_err());
}

#[test]
fn evaluate_params_preserve_script_and_request_return_value() {
    let params: serde_json::Value =
        serde_json::from_str(&browser_evaluate_params("document.title")).unwrap();

    assert_eq!(params["expression"], "document.title");
    assert_eq!(params["returnByValue"], true);
    assert_eq!(params["awaitPromise"], true);
}

#[test]
fn click_params_emit_pressed_and_released_mouse_events() {
    let params = browser_click_params(12.5, 24.0).unwrap();
    let pressed: serde_json::Value = serde_json::from_str(&params[0]).unwrap();
    let released: serde_json::Value = serde_json::from_str(&params[1]).unwrap();

    assert_eq!(pressed["type"], "mousePressed");
    assert_eq!(released["type"], "mouseReleased");
    assert_eq!(pressed["x"], 12.5);
    assert_eq!(pressed["y"], 24.0);
    assert_eq!(pressed["button"], "left");
    assert_eq!(pressed["clickCount"], 1);
    assert!(browser_click_params(f64::NAN, 0.0).is_err());
    assert!(browser_click_params(-1.0, 0.0).is_err());
}

#[test]
fn browser_screenshot_is_saved_with_a_safe_png_name() {
    let temp = tempfile::tempdir().unwrap();
    let png = [137, 80, 78, 71, 13, 10, 26, 10, 0];
    let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, png);

    let path = save_browser_screenshot(
        &serde_json::json!({ "data": data }).to_string(),
        temp.path(),
        "tab/unsafe:id",
    )
    .unwrap();

    assert_eq!(path.parent(), Some(temp.path()));
    assert_eq!(
        path.extension().and_then(|value| value.to_str()),
        Some("png")
    );
    assert!(!path.file_name().unwrap().to_string_lossy().contains('/'));
    assert_eq!(std::fs::read(path).unwrap(), png);
}

/// 原生 webview 的建立必须串行：前端挂载和 MCP 后台补建可能同时为同一个
/// tabId 建 webview。两条入口都得拿 create_lock，并都走 create_unlocked。
/// （建 webview 需要 Wry 的 AppHandle，mock_app 构造不出，只能扫源码守住接线。）
#[test]
fn every_native_create_path_holds_the_create_lock() {
    let manager = include_str!("browser_service.rs");
    let presentation = include_str!("browser_service/presentation.rs");
    let ensure = manager
        .split("pub fn ensure_background(")
        .nth(1)
        .expect("ensure_background exists");
    let ensure = &ensure[..ensure.find("\n    }\n").unwrap()];
    assert!(ensure.contains("self\n            .create_lock\n            .lock()"));
    assert!(ensure.contains("self.contains(tab_id)"));
    assert!(ensure.contains("self.create_unlocked(app, tab_id, url, bounds, false)"));

    let host = presentation
        .split("pub fn create_for_host(")
        .nth(1)
        .expect("create_for_host exists");
    let host = &host[..host.find("\n    }\n").unwrap()];
    assert!(host.find(".create_lock").unwrap() < host.find("self.contains(tab_id)").unwrap());
    assert!(host.contains("self.create_unlocked("));
    // 不允许再出现绕过锁的公开入口。
    assert!(!manager.contains("pub fn create(\n"));
}

#[test]
fn manager_rejects_tabs_outside_its_registry() {
    let manager = BrowserTabManager::default();

    assert!(manager.registered_label("unknown-tab").is_err());
    // 未注册的标签必须判为不可见，否则截图会跳过提帧、直接撞超时。
    assert!(!manager.is_visible("unknown-tab"));
}

#[test]
fn visibility_is_tracked_so_screenshots_know_to_raise_a_frame() {
    let manager = BrowserTabManager::default();
    manager.tabs.lock().unwrap().insert(
        "tab-1".to_string(),
        super::BrowserTabEntry {
            label: "browser-tab-1".to_string(),
            presentation: Default::default(),
            visibility: super::BrowserVisibility::new(false),
            automation: Default::default(),
            page_state: Default::default(),
            #[cfg(target_os = "macos")]
            native_operation: Default::default(),
        },
    );

    assert!(!manager.is_visible("tab-1"));
    manager
        .tabs
        .lock()
        .unwrap()
        .get_mut("tab-1")
        .unwrap()
        .visibility
        .user_requested(true);
    assert!(manager.is_visible("tab-1"));
    manager
        .tabs
        .lock()
        .unwrap()
        .get_mut("tab-1")
        .unwrap()
        .visibility
        .user_requested(false);
    assert!(!manager.is_visible("tab-1"));
}

#[cfg(target_os = "macos")]
#[test]
fn native_visibility_operations_serialize_per_tab_without_blocking_other_tabs() {
    let manager = BrowserTabManager::default();
    for tab_id in ["tab-a", "tab-b"] {
        manager.tabs.lock().unwrap().insert(
            tab_id.into(),
            super::BrowserTabEntry {
                label: tab_id.into(),
                presentation: Default::default(),
                visibility: super::BrowserVisibility::new(false),
                automation: Default::default(),
                page_state: Default::default(),
                native_operation: Default::default(),
            },
        );
    }
    let _first = manager
        .native_operation("tab-a")
        .unwrap()
        .try_lock_owned()
        .unwrap();
    assert!(manager
        .native_operation("tab-a")
        .unwrap()
        .try_lock_owned()
        .is_err());
    assert!(manager
        .native_operation("tab-b")
        .unwrap()
        .try_lock_owned()
        .is_ok());
}

#[test]
fn screenshot_timeout_explains_the_no_frame_cause() {
    let translated = super::describe_screenshot_failure("CDP method timed out".into());
    let message = translated.to_string();

    // 必须点明"没有帧"和可执行的下一步，而不是只说超时。
    assert!(message.contains("no frame"));
    assert!(message.contains("minimized"));
    assert!(message.contains("browser_evaluate"));

    // 非超时错误必须原样透传，不能被这条文案盖掉真实成因。
    let other = super::describe_screenshot_failure("response is not a PNG".into());
    assert_eq!(other.to_string(), "response is not a PNG");
}

#[test]
fn temporary_capture_restores_hidden_state_without_new_user_intent() {
    let mut visibility = super::BrowserVisibility::new(false);
    let capture = visibility.temporarily_show();
    assert!(visibility.visible);
    assert!(visibility.restore(capture));
    assert!(!visibility.visible);
}

#[test]
fn capture_cleanup_does_not_hide_a_tab_the_user_just_showed() {
    let mut visibility = super::BrowserVisibility::new(false);
    let capture = visibility.temporarily_show();
    visibility.user_requested(true);
    assert!(!visibility.restore(capture));
    assert!(visibility.visible);
}

#[test]
fn capture_cleanup_preserves_a_new_user_hide_request() {
    let mut visibility = super::BrowserVisibility::new(false);
    let capture = visibility.temporarily_show();
    visibility.user_requested(false);
    assert!(!visibility.restore(capture));
    assert!(!visibility.visible);
}

#[test]
fn old_capture_cleanup_cannot_hide_a_reopened_tab() {
    let capture = super::BrowserVisibility::new(false).temporarily_show();
    let mut reopened = super::BrowserVisibility::new(true);
    assert!(!reopened.restore(capture));
    assert!(reopened.visible);
}

#[test]
fn old_capture_cleanup_cannot_override_a_new_capture_after_user_request() {
    let mut visibility = super::BrowserVisibility::new(false);
    let first = visibility.temporarily_show();
    visibility.user_requested(false);
    let second = visibility.temporarily_show();
    assert!(!visibility.restore(first));
    assert!(visibility.visible);
    assert!(visibility.restore(second));
    assert!(!visibility.visible);
}

#[test]
fn screenshot_timeout_is_shorter_than_the_generic_cdp_timeout() {
    // 截图要么很快返回要么根本拿不到帧，等满通用超时只是让调用方多卡几秒。
    assert!(super::SCREENSHOT_CDP_TIMEOUT < super::DEFAULT_CDP_TIMEOUT);
    assert!(super::FIRST_FRAME_TIMEOUT < super::SCREENSHOT_CDP_TIMEOUT);
}

#[test]
fn first_frame_probe_waits_for_an_actual_composited_frame() {
    // 探针必须靠 rAF 而非 sleep：rAF 触发本身就是合成器已恢复的证据。
    assert!(super::FIRST_FRAME_PROBE.contains("requestAnimationFrame"));
    assert!(super::FIRST_FRAME_PROBE.starts_with("new Promise"));
}

#[test]
fn open_tab_event_validates_url_and_derives_title() {
    let event = BrowserOpenTabEvent::try_new("http://localhost:5173", None).unwrap();

    assert_eq!(event.url, "http://localhost:5173/");
    assert_eq!(event.title, "localhost");
    assert!(event.tab_id.starts_with("tab-"));
    assert_eq!(event.request_id, None);
    assert_eq!(
        BrowserOpenTabEvent::try_new("https://example.com", Some(" Preview "))
            .unwrap()
            .title,
        "Preview"
    );
    assert!(BrowserOpenTabEvent::try_new("file:///tmp/a.html", None).is_err());
}
