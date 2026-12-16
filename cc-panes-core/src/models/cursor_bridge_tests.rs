use super::*;

#[test]
fn action_do_renames_in_json() {
    let raw = serde_json::to_string(&CursorBridgeAction::Do).unwrap();
    assert_eq!(raw, "\"do\"");
    let parsed: CursorBridgeAction = serde_json::from_str("\"do\"").unwrap();
    assert_eq!(parsed, CursorBridgeAction::Do);
}
