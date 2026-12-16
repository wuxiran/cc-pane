use super::*;
use serde_json::json;

#[test]
fn hub_tools_parse_into_rmcp_tools() {
    let names: Vec<_> = hub_tools().iter().map(|t| t.name.to_string()).collect();
    assert_eq!(names, vec!["search_tools", "call_tool"]);
}

#[test]
fn call_arguments_accept_object_string_or_missing() {
    assert_eq!(call_arguments(None).unwrap(), json!({}));
    assert_eq!(
        call_arguments(Some(&json!({"a": 1}))).unwrap(),
        json!({"a": 1})
    );
    assert_eq!(
        call_arguments(Some(&json!("{\"a\":1}"))).unwrap(),
        json!({"a": 1})
    );
    assert!(call_arguments(Some(&json!([1]))).is_err());
    assert!(call_arguments(Some(&json!("not json"))).is_err());
}
