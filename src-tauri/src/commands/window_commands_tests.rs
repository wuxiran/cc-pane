use super::is_popup_window_label;

#[test]
fn popup_label_guard_accepts_real_popup_windows() {
    assert!(is_popup_window_label("popup-tab-1"));
    assert!(is_popup_window_label("popup-abc"));
}

#[test]
fn popup_label_guard_rejects_bare_prefix_and_other_windows() {
    // 裸前缀没有 tabId，无法定位窗口，拒绝。
    assert!(!is_popup_window_label("popup-"));
    // 其他窗口不得被本命令抢焦点。
    assert!(!is_popup_window_label("main"));
    assert!(!is_popup_window_label("layout-switcher"));
    assert!(!is_popup_window_label("screenshot"));
    assert!(!is_popup_window_label(""));
}
