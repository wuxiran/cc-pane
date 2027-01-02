use super::*;

fn parse(value: serde_json::Value) -> std::result::Result<McpLaunchTaskParams, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

#[test]
fn internal_fields_are_never_accepted_from_callers() {
    // 内部字段无论用 camelCase 还是 snake_case 传进来都被忽略，保持默认值。
    let params = parse(serde_json::json!({
        "projectPath": "/p",
        "dispatchBindingId": "b", "dispatch_binding_id": "b",
        "dispatchTaskId": "t", "dispatch_task_id": "t",
        "adapterOptions": { "x": 1 }, "adapter_options": { "x": 1 },
        "allowResumeWithPrompt": true, "allow_resume_with_prompt": true,
        "bindingMetadata": { "k": "v" }, "binding_metadata": { "k": "v" },
        "inheritedParentTabId": "tab", "inherited_parent_tab_id": "tab",
        "dispatchOrigin": "workflow", "dispatch_origin": "workflow",
        "inheritedAttribution": { "parentChatId": "c" },
        "inherited_attribution": { "parent_chat_id": "c" },
        "launchFence": { "epoch": 1 }, "launch_fence": { "epoch": 1 },
    }))
    .unwrap();
    assert_eq!(params.project_path, "/p");
    assert!(params.dispatch_binding_id.is_none());
    assert!(params.dispatch_task_id.is_none());
    assert!(params.adapter_options.is_none());
    assert!(!params.allow_resume_with_prompt);
    assert!(params.binding_metadata.is_none());
    assert!(params.inherited_parent_tab_id.is_none());
    assert!(params.dispatch_origin.is_none());
    assert!(params.inherited_attribution.is_none());
    assert!(params.launch_fence.is_none());
}

#[test]
fn minimal_params_default_every_optional_field() {
    let params = parse(serde_json::json!({ "projectPath": "/p" })).unwrap();
    assert!(params.prompt.is_none());
    assert!(params.provider_account_id.is_none());
    assert!(params.result_schema.is_none());
    assert!(params.cli_tool.is_none());
    assert!(params.parent_binding_id.is_none());
    assert!(params.parent_session_id.is_none());
}

#[test]
fn wire_names_are_camel_case_only_without_snake_case_aliases() {
    let params = parse(serde_json::json!({
        "projectPath": "/p",
        "providerAccountId": "acct",
        "resultSchema": { "type": "object" },
        "parentBindingId": "pb",
        "cliTool": "codex",
        "cwd": "/w",
    }))
    .unwrap();
    assert_eq!(params.provider_account_id.as_deref(), Some("acct"));
    assert_eq!(
        params.result_schema,
        Some(serde_json::json!({ "type": "object" }))
    );
    assert_eq!(params.parent_binding_id.as_deref(), Some("pb"));
    assert_eq!(params.cli_tool.as_deref(), Some("codex"));
    assert_eq!(params.cwd.as_deref(), Some("/w"));

    // snake_case 不是别名：必填的 projectPath 缺失即报错，可选字段被忽略。
    let error = parse(serde_json::json!({ "project_path": "/p" })).unwrap_err();
    assert!(error.contains("projectPath"), "{error}");
    let params = parse(serde_json::json!({
        "projectPath": "/p",
        "provider_account_id": "acct",
        "parent_binding_id": "pb",
    }))
    .unwrap();
    assert!(params.provider_account_id.is_none());
    assert!(params.parent_binding_id.is_none());
}

#[test]
fn effort_is_validated_and_normalized() {
    assert_eq!(normalized_effort(None), Ok(None));
    assert_eq!(normalized_effort(Some("  ")), Ok(None));
    assert_eq!(
        normalized_effort(Some(" XHigh ")),
        Ok(Some("xhigh".to_string()))
    );
    let error = normalized_effort(Some("turbo")).unwrap_err();
    assert!(
        error.contains("turbo") && error.contains("xhigh"),
        "{error}"
    );
}

/// 派发的 modelId 与 effort 各自独立：effort 落到 adapter option `effort`（请求覆盖启动档），
/// modelId 仍走 spec.model_id → provider resolver → `__ccpanesModelId`。
#[test]
fn dispatch_effort_becomes_a_session_adapter_option() {
    use crate::launch_spec::DesktopLaunchSpec;
    use cc_panes_core::services::session_launch::spec::LaunchSpec;

    let params = parse(serde_json::json!({
        "projectPath": "/p",
        "prompt": "go",
        "cliTool": "antigravity",
        "modelId": "gemini-4-neon",
        "effort": "High",
    }))
    .unwrap();
    assert_eq!(params.effort.as_deref(), Some("High"));
    let spec = LaunchSpec::from_mcp(params, None);
    assert_eq!(spec.model_id.as_deref(), Some("gemini-4-neon"));
    assert_eq!(
        spec.adapter_options
            .as_ref()
            .and_then(|options| options.get("effort")),
        Some(&serde_json::json!("high"))
    );

    let spec = LaunchSpec::from_mcp(
        parse(serde_json::json!({ "projectPath": "/p", "prompt": "go" })).unwrap(),
        None,
    );
    assert!(spec.adapter_options.is_none());
}
