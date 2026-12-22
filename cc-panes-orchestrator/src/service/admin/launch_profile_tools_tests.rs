use super::*;

#[test]
fn test_normalize_cli_launcher_tool_id_accepts_registered_tools() {
    let supported = vec![
        "claude".to_string(),
        "codex".to_string(),
        "gemini".to_string(),
    ];

    assert_eq!(
        normalize_cli_launcher_tool_id(" Claude ", &supported).unwrap(),
        "claude"
    );
    assert_eq!(
        normalize_cli_launcher_tool_id("codex", &supported).unwrap(),
        "codex"
    );
}

#[test]
fn test_normalize_cli_launcher_tool_id_rejects_none_and_unknown() {
    let supported = vec!["claude".to_string()];

    assert!(normalize_cli_launcher_tool_id("none", &supported)
        .unwrap_err()
        .contains("does not have a launcher"));
    assert!(normalize_cli_launcher_tool_id("claude-wrapper", &supported)
        .unwrap_err()
        .contains("Unknown cliToolId"));
}

#[test]
fn test_normalize_cli_launcher_override_command_trims_quotes_and_clears_blank() {
    assert_eq!(
        normalize_cli_launcher_override_command(r#" "C:\Program Files\claude-wrapper.exe" "#)
            .unwrap()
            .as_deref(),
        Some(r"C:\Program Files\claude-wrapper.exe")
    );
    assert_eq!(
        normalize_cli_launcher_override_command("   ").unwrap(),
        None
    );
}

#[test]
fn test_normalize_cli_launcher_override_command_rejects_shell_operators() {
    assert!(normalize_cli_launcher_override_command("claude; rm -rf /").is_err());
    assert!(normalize_cli_launcher_override_command("claude\n--version").is_err());
}

#[test]
fn test_parse_runtime_config_modes() {
    assert_eq!(
        parse_runtime_mcp_mode(Some("custom")).unwrap(),
        LaunchProfileMcpMode::Custom
    );
    assert_eq!(
        parse_runtime_skill_mode(Some("disabled")).unwrap(),
        LaunchProfileSkillMode::Disabled
    );
    assert_eq!(
        parse_bridge_mode(Some("nativeHttp")).unwrap(),
        BridgeMode::NativeHttp
    );
    assert!(parse_runtime_mcp_mode(Some("unknown")).is_err());
}

#[test]
fn launch_profile_mcp_yolo_gate_requires_explicit_permission() {
    assert!(ensure_mcp_yolo_profile_allowed(false, false).is_ok());
    assert!(ensure_mcp_yolo_profile_allowed(true, true).is_ok());

    let error = ensure_mcp_yolo_profile_allowed(true, false).unwrap_err();
    assert!(error.contains("allowMcpYoloProfiles"));
    assert!(error.contains("设置"));
}

#[test]
fn launch_profile_mcp_list_bind_unbind_and_delete_guard_round_trip() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let profile_service = LaunchProfileService::new(dir.path().join("launch-profiles.json"));
    let workspace_service = WorkspaceService::new(dir.path().join("workspaces"));
    workspace_service
        .create_workspace("workspace-a", Some("/tmp/workspace-a"))
        .expect("create workspace");

    let profile = profile_service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Claude YOLO".into()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: HashMap::new(),
            target_tools: vec!["claude".into()],
            target_runtime: Some("local".into()),
            yolo_mode: true,
            mcp_policy: Default::default(),
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            is_default: false,
        })
        .expect("create profile");

    let listed = list_launch_profiles_impl(&profile_service);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, profile.id);
    assert_eq!(listed[0].cli_tool.as_deref(), Some("claude"));
    // 运行配置不区分运行位置：传入的 targetRuntime 被忽略，一份配置多处通用
    assert_eq!(listed[0].runtime, None);
    assert!(listed[0].yolo);
    assert!(listed[0].is_default);

    bind_workspace_launch_profile_impl(
        &profile_service,
        &workspace_service,
        true,
        McpBindWorkspaceLaunchProfileParams {
            workspace_name: "workspace-a".into(),
            profile_id: Some(profile.id.clone()),
        },
    )
    .expect("bind profile");
    assert_eq!(
        workspace_service
            .get_workspace("workspace-a")
            .expect("load bound workspace")
            .launch_profile_id
            .as_deref(),
        Some(profile.id.as_str())
    );

    let gate_error = bind_workspace_launch_profile_impl(
        &profile_service,
        &workspace_service,
        false,
        McpBindWorkspaceLaunchProfileParams {
            workspace_name: "workspace-a".into(),
            profile_id: Some(profile.id.clone()),
        },
    )
    .unwrap_err();
    assert!(gate_error.contains("allowMcpYoloProfiles"));

    let error =
        delete_launch_profile_impl(&profile_service, &workspace_service, &profile.id).unwrap_err();
    assert!(error.contains("workspace-a"));
    assert!(error.contains("解绑"));

    bind_workspace_launch_profile_impl(
        &profile_service,
        &workspace_service,
        false,
        McpBindWorkspaceLaunchProfileParams {
            workspace_name: "workspace-a".into(),
            profile_id: None,
        },
    )
    .expect("unbind profile");
    assert!(workspace_service
        .get_workspace("workspace-a")
        .expect("load unbound workspace")
        .launch_profile_id
        .is_none());

    delete_launch_profile_impl(&profile_service, &workspace_service, &profile.id)
        .expect("delete unbound profile");
    assert!(profile_service.get_profile(&profile.id).is_none());
}

#[test]
fn test_build_runtime_shared_mcp_servers_allocates_and_reuses_ports() {
    let mut config = SharedMcpConfig::default();
    config.servers.insert(
        "context7".into(),
        SharedMcpServerConfig {
            command: "npx".into(),
            args: vec!["-y".into(), "@upstash/context7-mcp".into()],
            env: HashMap::new(),
            shared: true,
            port: 3100,
            bridge_mode: BridgeMode::McpProxy,
            remote: None,
        },
    );
    let params = vec![
        McpRuntimeSharedMcpServerParams {
            name: "context7".into(),
            command: "npx".into(),
            args: Some(vec!["-y".into(), "@upstash/context7-mcp".into()]),
            env: None,
            shared: None,
            port: None,
            bridge_mode: None,
        },
        McpRuntimeSharedMcpServerParams {
            name: "playwright".into(),
            command: "npx".into(),
            args: Some(vec!["-y".into(), "@playwright/mcp".into()]),
            env: None,
            shared: None,
            port: None,
            bridge_mode: None,
        },
    ];

    let servers = build_runtime_shared_mcp_servers(&params, &config).unwrap();

    assert_eq!(servers[0].0, "context7");
    assert_eq!(servers[0].1.port, 3100);
    assert_eq!(servers[1].0, "playwright");
    assert_eq!(servers[1].1.port, 3101);
}
