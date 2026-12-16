use super::*;

#[test]
fn test_encode_vms_workspace() {
    assert_eq!(
        encode_claude_project_path(r"I:\vms-workspace"),
        "I--vms-workspace"
    );
}

#[test]
fn test_encode_vms_project() {
    assert_eq!(
        encode_claude_project_path(r"D:\04_workspace_rust\vms"),
        "D--04-workspace-rust-vms"
    );
}

#[test]
fn test_encode_cc_book() {
    assert_eq!(
        encode_claude_project_path(r"D:\04_workspace_rust\cc-book"),
        "D--04-workspace-rust-cc-book"
    );
}

#[test]
fn test_encode_unix_path() {
    assert_eq!(
        encode_claude_project_path("/home/user/my_project"),
        "-home-user-my-project"
    );
}

#[test]
fn test_is_match_true() {
    assert!(is_claude_project_match(
        "D--04-workspace-rust-vms",
        r"D:\04_workspace_rust\vms"
    ));
}

#[test]
fn test_is_match_false() {
    assert!(!is_claude_project_match(
        "D--04-workspace-rust-cc-book",
        r"D:\04_workspace_rust\vms"
    ));
}
