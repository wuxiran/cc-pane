use super::*;

#[test]
fn control_arg_values_follow_runtime_schema() {
    let tool = ToolDefinition {
        name: "demo".to_string(),
        description: None,
        input_schema: json!({
            "properties": {
                "count": { "type": "integer" },
                "enabled": { "type": "boolean" },
                "label": { "type": "string" }
            }
        }),
    };
    let value = parse_arguments(
        None,
        &[
            "count=3".to_string(),
            "enabled=true".to_string(),
            "label=003".to_string(),
        ],
        &tool,
    )
    .unwrap();
    assert_eq!(value["count"], 3);
    assert_eq!(value["enabled"], true);
    assert_eq!(value["label"], "003");
}

#[test]
fn stale_filter_ignores_terminal_bindings() {
    let live = HashSet::new();
    assert!(!binding_is_stale(
        &json!({ "status": "completed", "sessionId": "gone" }),
        &live
    ));
    assert!(binding_is_stale(
        &json!({ "status": "running", "sessionId": "gone" }),
        &live
    ));
}

#[test]
fn offline_conflict_maps_to_exit_code_four() {
    let exit = offline_error(OfflineDbError::Conflict("changed".to_string()));
    assert_eq!(exit.code, 4);
}
