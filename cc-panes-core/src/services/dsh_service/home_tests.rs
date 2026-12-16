use super::*;

#[test]
fn env_override_wins_and_blank_counts_as_unset() {
    let home = Path::new("/Users/me");
    assert_eq!(
        resolve_user_home(Some("/opt/dsh"), Some(home)),
        Some(PathBuf::from("/opt/dsh"))
    );
    assert_eq!(
        resolve_user_home(Some("~/x"), Some(home)),
        Some(PathBuf::from("/Users/me/x"))
    );
    assert_eq!(
        resolve_user_home(Some("   "), Some(home)),
        Some(PathBuf::from("/Users/me/.dsh"))
    );
    assert_eq!(resolve_user_home(None, None), None);
}

#[test]
fn an_empty_directory_is_not_an_environment() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!looks_like_dsh_home(dir.path()));
    std::fs::write(dir.path().join(".anonymous-user-id"), "x").unwrap();
    assert!(!looks_like_dsh_home(dir.path()));
    std::fs::create_dir_all(dir.path().join("profiles/web")).unwrap();
    assert!(looks_like_dsh_home(dir.path()));
}

#[test]
fn a_decision_for_another_home_counts_as_not_asked() {
    let state = DshLinkState {
        decision: DshLinkDecision::Declined,
        user_home: Some("/a".into()),
        ..Default::default()
    };
    assert_eq!(
        state.decision_for(Path::new("/a")),
        DshLinkDecision::Declined
    );
    assert_eq!(state.decision_for(Path::new("/b")), DshLinkDecision::None);
}
