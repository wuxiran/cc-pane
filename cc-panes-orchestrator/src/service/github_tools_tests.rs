use super::*;

#[test]
fn only_explicit_approval_counts() {
    assert!(merge_approved(r#"{"approved":true}"#));
    assert!(!merge_approved(r#"{"approved":false}"#));
    assert!(!merge_approved(r#"{"approved":"true"}"#));
    assert!(!merge_approved("{}"));
    assert!(!merge_approved("not json"));
}

#[test]
fn confirm_event_is_camel_case() {
    let event = GhMergeConfirmEvent {
        request_id: "r".into(),
        project_path: "/p".into(),
        number: 3,
        title: "t".into(),
        url: "u".into(),
        base_ref_name: "main".into(),
        head_ref_name: "feat".into(),
        method: MergeMethod::Squash,
    };
    let value = serde_json::to_value(&event).unwrap();
    assert_eq!(value["requestId"], "r");
    assert_eq!(value["baseRefName"], "main");
    assert_eq!(value["method"], "squash");
}
