use super::normalize_workspace_name;

#[test]
fn normalize_returns_none_for_empty() {
    assert_eq!(normalize_workspace_name(None), None);
    assert_eq!(normalize_workspace_name(Some("")), None);
    assert_eq!(normalize_workspace_name(Some("   ")), None);
    assert_eq!(normalize_workspace_name(Some("\t\n")), None);
}

#[test]
fn normalize_trims_and_keeps_value() {
    assert_eq!(normalize_workspace_name(Some("ws")).as_deref(), Some("ws"));
    assert_eq!(
        normalize_workspace_name(Some("  cc-pane  ")).as_deref(),
        Some("cc-pane")
    );
}
