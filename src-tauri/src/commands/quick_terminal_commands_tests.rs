use super::*;

#[test]
fn label_passes_popup_guard_format() {
    // 与 window_commands::is_popup_window_label 同逻辑：popup- 前缀 + 非空后缀
    assert!(QUICK_TERMINAL_LABEL.starts_with("popup-"));
    let suffix = &QUICK_TERMINAL_LABEL["popup-".len()..];
    assert!(!suffix.is_empty(), "suffix must not be empty");
    assert_eq!(suffix, "quick-terminal");
}

#[test]
fn tab_data_json_has_required_fields() {
    let json = build_quick_terminal_tab_data("/home/user");
    let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
    assert_eq!(parsed["tabId"], QUICK_TERMINAL_TAB_ID);
    assert_eq!(parsed["paneId"], QUICK_TERMINAL_TAB_ID);
    assert!(parsed["sessionId"].is_null());
    assert_eq!(parsed["projectPath"], "/home/user");
    assert_eq!(parsed["mode"], "quick");
    assert_eq!(parsed["title"], "Quick Terminal");
}

#[test]
fn resolve_project_path_uses_home_when_present() {
    let home = Path::new("/home/tester");
    assert_eq!(resolve_project_path_from_home(Some(home)), "/home/tester");
}

#[test]
fn resolve_project_path_falls_back_when_home_missing() {
    assert_eq!(resolve_project_path_from_home(None), ".");
    assert_eq!(resolve_project_path_from_home(Some(Path::new(""))), ".");
}

#[test]
fn height_fraction_is_clamped() {
    assert_eq!(effective_height_fraction(5.0), MAX_HEIGHT_FRACTION);
    assert_eq!(effective_height_fraction(0.01), MIN_HEIGHT_FRACTION);
    assert_eq!(effective_height_fraction(0.5), 0.5);
}

#[test]
fn non_finite_height_fraction_falls_back() {
    assert_eq!(
        effective_height_fraction(f64::NAN),
        FALLBACK_HEIGHT_FRACTION
    );
    assert_eq!(
        effective_height_fraction(f64::INFINITY),
        FALLBACK_HEIGHT_FRACTION
    );
}

#[test]
fn fallback_rect_is_nonzero() {
    let (x, y, w, h) = FALLBACK_RECT;
    assert!(w > 0.0 && h > 0.0);
    assert!(x.is_finite() && y.is_finite());
}
