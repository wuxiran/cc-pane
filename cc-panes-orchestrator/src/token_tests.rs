use super::*;

#[test]
fn clones_share_the_rotated_value() {
    let token = OrchestratorToken::new("old");
    let shared = token.clone();
    assert!(shared.matches("old"));
    token.replace("new".into());
    assert!(!shared.matches("old"));
    assert!(shared.matches("new"));
    assert_eq!(shared.current(), "new");
}
