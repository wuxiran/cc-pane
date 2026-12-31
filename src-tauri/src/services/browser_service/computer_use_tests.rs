use super::*;

#[test]
fn native_dispatch_guard_rejects_navigation_after_validation() {
    let page = std::sync::Arc::new(Mutex::new(BrowserPageState {
        title: String::new(),
        generation: 1,
        token: Some("seen".into()),
        url: Some("https://fixture.test/".into()),
        ..Default::default()
    }));
    let guard = BrowserInputGuard {
        page: page.clone(),
        token: "seen".into(),
        url: "https://fixture.test/".into(),
    };
    assert!(guard.validate("https://fixture.test/").is_ok());
    assert!(guard.validate("https://fixture.test/other").is_err());
    page.lock().unwrap().invalidate();
    assert_eq!(
        guard.validate("https://fixture.test/").unwrap_err().code(),
        Some("BROWSER_PAGE_CHANGED")
    );
}

#[tokio::test]
async fn queued_actions_recheck_page_tokens_and_other_tabs_remain_available() {
    let manager = std::sync::Arc::new(BrowserTabManager::default());
    for tab in ["one", "two"] {
        manager.tabs.lock().unwrap().insert(
            tab.into(),
            BrowserTabEntry {
                label: tab.into(),
                presentation: Default::default(),
                visibility: BrowserVisibility::new(true),
                automation: Default::default(),
                page_state: Default::default(),
                #[cfg(target_os = "macos")]
                native_operation: Default::default(),
            },
        );
    }
    manager.page_state("one").unwrap().lock().unwrap().token = Some("observed".into());
    let active = manager.automation("one").unwrap().lock_owned().await;
    assert!(manager.try_automation("one").is_err());
    assert!(manager.try_automation("two").is_ok());
    let queued_manager = manager.clone();
    let queued = tokio::spawn(async move {
        let _operation = queued_manager.automation("one").unwrap().lock_owned().await;
        queued_manager.validate_token("one", "observed")
    });
    manager.invalidate_snapshot("one").unwrap();
    drop(active);
    assert!(queued.await.unwrap().is_err());
}
#[test]
fn computer_use_errors_are_not_reported_as_success() {
    assert!(decode_result(r#"{"result":{"value":{"error":"Stale browser snapshot"}}}"#).is_err());
    assert!(decode_result(r#"{"exceptionDetails":{"text":"page error"}}"#).is_err());
    assert!(decode_result("truncated...").is_err());
    assert_eq!(
        decode_result(r#"{"result":{"value":{"success":true}}}"#).unwrap()["success"],
        true
    );
}
#[test]
fn computer_use_keys_do_not_allow_os_shortcuts_or_unbounded_input() {
    assert_eq!(key_description("Enter").unwrap(), ("Enter", 13));
    for key in ["Meta+Q", "Ctrl+W", "", "a"] {
        assert!(key_description(key).is_err());
    }
}
