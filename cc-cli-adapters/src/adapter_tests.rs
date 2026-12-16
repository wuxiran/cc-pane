use super::*;
use crate::{ClaudeAdapter, CodexAdapter, GrokAdapter, OpenCodeAdapter};

fn valid_claude_permission_request() -> serde_json::Value {
    serde_json::json!({
        "hook_event_name": "PermissionRequest",
        "session_id": "claude-session",
        "tool_use_id": "toolu_01H",
        "tool_name": "Bash",
        "tool_input": { "command": "cargo test" },
        "permission_suggestions": []
    })
}

#[test]
fn unattended_claude_capability_accepts_only_structured_permission_requests() {
    let adapter = ClaudeAdapter::new();

    assert_eq!(
        adapter.permission_request_capability(),
        Some(PermissionRequestCapability::ClaudeSynchronousHook)
    );
    let request = adapter
        .validate_permission_request(&valid_claude_permission_request())
        .expect("valid PermissionRequest");
    assert_eq!(request.tool_use_id, "toolu_01H");
    assert_eq!(request.tool_name, "Bash");
    assert_eq!(
        request.tool_input,
        serde_json::json!({ "command": "cargo test" })
    );
}

#[test]
fn unattended_claude_rejects_missing_id_notification_and_elicitation() {
    let adapter = ClaudeAdapter::new();

    let mut missing_id = valid_claude_permission_request();
    missing_id.as_object_mut().unwrap().remove("tool_use_id");
    assert_eq!(
        adapter.validate_permission_request(&missing_id),
        Err(PermissionRequestValidationError::MissingToolUseId)
    );

    for event in ["Notification", "Elicitation"] {
        let mut payload = valid_claude_permission_request();
        payload["hook_event_name"] = serde_json::json!(event);
        assert_eq!(
            adapter.validate_permission_request(&payload),
            Err(PermissionRequestValidationError::UnsupportedEvent)
        );
    }

    let mut missing_name = valid_claude_permission_request();
    missing_name.as_object_mut().unwrap().remove("tool_name");
    assert_eq!(
        adapter.validate_permission_request(&missing_name),
        Err(PermissionRequestValidationError::MissingToolName)
    );

    let mut invalid_input = valid_claude_permission_request();
    invalid_input["tool_input"] = serde_json::Value::Null;
    assert_eq!(
        adapter.validate_permission_request(&invalid_input),
        Err(PermissionRequestValidationError::InvalidToolInput)
    );
}

#[test]
fn unattended_non_claude_adapters_fail_closed() {
    let payload = valid_claude_permission_request();
    let adapters: Vec<Box<dyn CliToolAdapter>> = vec![
        Box::new(CodexAdapter::new()),
        Box::new(GrokAdapter::new()),
        Box::new(OpenCodeAdapter::new()),
    ];

    for adapter in adapters {
        assert_eq!(adapter.permission_request_capability(), None);
        assert_eq!(
            adapter.validate_permission_request(&payload),
            Err(PermissionRequestValidationError::UnsupportedCli)
        );
    }
}
