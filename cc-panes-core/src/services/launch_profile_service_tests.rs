use super::preview::preview_cli_tool;
use super::*;
use crate::models::launch_profile::{
    LaunchProfileDraft, LaunchProfileMcpMode, LaunchProfilePreviewRequest, LaunchProfileSkillMode,
    LaunchProviderSelection,
};
use crate::models::provider::{Provider, ProviderType};
use crate::models::shared_mcp::SharedMcpConfig;
use crate::models::CliTool;
use crate::services::UserSkillService;
use cc_cli_adapters::CliToolRegistry;
use std::collections::HashMap;

fn provider(id: &str) -> Provider {
    // 归一成账号结构（与 `ProviderService::list_providers()` 的产出一致）。
    crate::services::ProviderService::normalize_legacy_provider(Provider {
        id: id.to_string(),
        name: id.to_string(),
        provider_type: ProviderType::Anthropic,
        api_key: Some("test-secret".to_string()),
        base_url: None,
        region: None,
        project_id: None,
        aws_profile: None,
        config_dir: None,
        models: Vec::new(),
        default_model_id: None,
        codex_wire_api: None,
        is_default: false,
        ..Provider::default()
    })
    .expect("test provider should normalize")
}

fn test_service() -> LaunchProfileService {
    test_service_with_external_roots(Vec::new(), None)
}

fn test_service_with_external_roots(
    skill_roots: Vec<(String, PathBuf)>,
    plugins_root: Option<PathBuf>,
) -> LaunchProfileService {
    let dir = std::env::temp_dir().join(format!(
        "cc-panes-launch-profile-test-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("launch-profiles.json");
    let plugins_root = plugins_root.unwrap_or_else(|| dir.join("plugins"));
    let external_skill_registry = Arc::new(ExternalSkillRegistry::with_roots_for_test(
        skill_roots,
        plugins_root,
    ));
    LaunchProfileService::new_with_external_skill_registry(path, external_skill_registry)
}

fn write_external_skill(root: &Path, id: &str, content: &str) {
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("SKILL.md"), content).unwrap();
}

fn workspace(profile_id: &str) -> Workspace {
    let mut workspace = Workspace::new("workspace".to_string(), Some("/tmp/workspace".into()));
    workspace.provider_id = Some("workspace-provider".into());
    workspace.launch_profile_id = Some(profile_id.into());
    workspace
}

fn shared_mcp_config() -> SharedMcpConfig {
    let mut config = SharedMcpConfig::default();
    config.servers.insert(
        "context7".into(),
        crate::models::shared_mcp::SharedMcpServerConfig {
            command: "npx".into(),
            args: vec!["-y".into(), "@upstash/context7-mcp".into()],
            env: HashMap::new(),
            shared: true,
            port: 3100,
            bridge_mode: Default::default(),
            remote: None,
        },
    );
    config
}

#[test]
fn resolve_profile_defers_provider_projection_to_shared_resolver() {
    let service = test_service();
    let profile = service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Profile".into()),
            alias: None,
            description: None,
            provider_id: Some("profile-provider".into()),
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: Vec::new(),
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            is_default: false,
        })
        .unwrap();
    let workspace = workspace(&profile.id);
    let providers = vec![
        provider("explicit-provider"),
        provider("profile-provider"),
        provider("workspace-provider"),
    ];
    let request = LaunchProfilePreviewRequest {
        profile_id: Some(profile.id),
        use_system_default: false,
        workspace_name: Some(workspace.name.clone()),
        project_id: None,
        provider_id: Some("explicit-provider".into()),
        provider_account_id: None,
        model_id: None,
        provider_selection: LaunchProviderSelection::Inherit,
        cli_tool: Some("claude".to_string()),
        runtime_kind: None,
    };

    let workspaces = [workspace];
    let resolution = service.resolve_profile(
        &request,
        &workspaces,
        &providers,
        &SharedMcpConfig::default(),
        &HashMap::new(),
    );

    assert_eq!(resolution.provider_id, None);
    assert_eq!(resolution.provider_name, None);
    assert!(!resolution.degraded);

    let projected = service
        .resolve_profile_with_provider(
            &request,
            &workspaces,
            &providers,
            None,
            &SharedMcpConfig::default(),
            &HashMap::new(),
            &CliToolRegistry::with_builtin_adapters(),
        )
        .unwrap();
    assert_eq!(projected.provider_id.as_deref(), Some("explicit-provider"));
    assert_eq!(
        projected.provider_name.as_deref(),
        Some("explicit-provider")
    );
}

#[test]
fn preview_reports_portable_skill_and_orchestration_support_for_ccpanes_mcp() {
    let service = test_service();
    let request = LaunchProfilePreviewRequest {
        profile_id: None,
        use_system_default: true,
        workspace_name: None,
        project_id: None,
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        provider_selection: LaunchProviderSelection::Inherit,
        cli_tool: Some("claude".into()),
        runtime_kind: None,
    };

    let resolution = service
        .resolve_profile_with_provider(
            &request,
            &[],
            &[],
            None,
            &SharedMcpConfig::default(),
            &HashMap::new(),
            &CliToolRegistry::with_builtin_adapters(),
        )
        .unwrap();
    let compatibility = resolution
        .skill_compatibility
        .expect("compatibility preview");

    assert_eq!(compatibility.cli_tool, "claude");
    assert!(compatibility.can_use_portable_skills);
    assert!(compatibility.can_control_orchestration);
    assert!(compatibility.can_report_result);
    assert!(compatibility.reason.is_none());
    assert_eq!(
        compatibility.delivery_modes,
        vec![
            cc_cli_adapters::SkillDeliveryMode::NativeCommand,
            cc_cli_adapters::SkillDeliveryMode::NativeSkill,
            cc_cli_adapters::SkillDeliveryMode::SessionPrompt,
        ]
    );
    assert!(!resolution.degraded);
}

#[test]
fn preview_cli_tool_normalizes_case_and_whitespace() {
    assert_eq!(preview_cli_tool(Some("  CoDeX ")).unwrap(), CliTool::Codex);
    assert_eq!(preview_cli_tool(Some(" Pi ")).unwrap(), CliTool::Pi);
    assert_eq!(preview_cli_tool(Some(" NONE ")).unwrap(), CliTool::None);
}

#[test]
fn profile_matching_normalizes_cli_case_and_whitespace() {
    let service = test_service();
    let profile = mk_profile(&service, "Codex Default", &["codex"], None, false, true);
    let (resolved, diagnostic) = service.resolve_launch_profile_with_diagnostic(
        Some(&profile.id),
        None,
        None,
        Some("  CoDeX "),
        Some("local"),
    );

    assert_eq!(
        resolved.as_ref().map(|profile| profile.id.as_str()),
        Some(profile.id.as_str())
    );
    assert!(diagnostic.is_none());
}

#[test]
fn preview_keeps_portable_skill_delivery_when_ccpanes_mcp_is_disabled() {
    let service = test_service();
    let profile = service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("No CC-Panes MCP".into()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["claude".into()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: crate::models::launch_profile::LaunchProfileMcpPolicy {
                include_ccpanes_mcp: false,
                ..Default::default()
            },
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            is_default: false,
        })
        .unwrap();
    let request = LaunchProfilePreviewRequest {
        profile_id: Some(profile.id),
        use_system_default: false,
        workspace_name: None,
        project_id: None,
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        provider_selection: LaunchProviderSelection::Inherit,
        cli_tool: Some("claude".into()),
        runtime_kind: None,
    };

    let resolution = service
        .resolve_profile_with_provider(
            &request,
            &[],
            &[],
            None,
            &SharedMcpConfig::default(),
            &HashMap::new(),
            &CliToolRegistry::with_builtin_adapters(),
        )
        .unwrap();
    let compatibility = resolution
        .skill_compatibility
        .expect("compatibility preview");

    assert!(compatibility.can_use_portable_skills);
    assert!(!compatibility.can_control_orchestration);
    assert!(!compatibility.can_report_result);
    assert_eq!(compatibility.reason.as_deref(), Some("ccpanesMcpDisabled"));
    assert!(!resolution.degraded);
}

fn mk_profile(
    service: &LaunchProfileService,
    name: &str,
    tools: &[&str],
    runtime: Option<&str>,
    yolo: bool,
    is_default: bool,
) -> LaunchProfile {
    service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some(name.into()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: tools.iter().map(|tool| tool.to_string()).collect(),
            target_runtime: runtime.map(str::to_string),
            yolo_mode: yolo,
            mcp_policy: Default::default(),
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            is_default,
        })
        .unwrap()
}

#[test]
fn diagnostic_none_when_explicit_profile_matches_cli() {
    let service = test_service();
    let codex = mk_profile(&service, "Codex YOLO", &["codex"], None, true, false);
    let (resolved, diag) = service.resolve_launch_profile_with_diagnostic(
        Some(&codex.id),
        None,
        None,
        Some("codex"),
        Some("local"),
    );
    assert_eq!(
        resolved.as_ref().map(|profile| profile.yolo_mode),
        Some(true)
    );
    assert!(diag.is_none());
}

#[test]
fn diagnostic_flags_cli_mismatch_and_yolo_not_applied() {
    let service = test_service();
    // 用户在 codex-only 的 profile 上开了 YOLO
    let codex_yolo = mk_profile(&service, "Codex YOLO", &["codex"], None, true, false);
    // 存在一个 claude 默认（无 YOLO）供回落
    mk_profile(&service, "Claude Default", &["claude"], None, false, true);
    // 显式选中 codex-yolo，但本次启动的是 claude
    let (resolved, diag) = service.resolve_launch_profile_with_diagnostic(
        Some(&codex_yolo.id),
        None,
        None,
        Some("claude"),
        Some("local"),
    );
    // 关键：静默回落到 claude 默认 → YOLO 未生效
    assert_eq!(
        resolved.as_ref().map(|profile| profile.yolo_mode),
        Some(false)
    );
    let diag = diag.expect("显式 profile 因 CLI 不匹配被丢弃时应给出诊断");
    assert!(diag.cli_mismatch);
    assert!(!diag.runtime_mismatch);
    assert_eq!(diag.requested_profile_id, codex_yolo.id);
    assert_eq!(diag.used_profile_name.as_deref(), Some("Claude Default"));
}

/// 一份配置多处通用：显式选中的配置在本机 / WSL / SSH 都生效，不再因运行位置被丢弃。
#[test]
fn explicit_profile_applies_in_every_runtime() {
    let service = test_service();
    let profile = mk_profile(&service, "Codex", &["codex"], Some("local"), true, false);
    for runtime in ["local", "wsl", "ssh"] {
        let (resolved, diag) = service.resolve_launch_profile_with_diagnostic(
            Some(&profile.id),
            None,
            None,
            Some("codex"),
            Some(runtime),
        );
        assert_eq!(
            resolved.map(|p| p.id),
            Some(profile.id.clone()),
            "{runtime}"
        );
        assert!(diag.is_none(), "{runtime}");
    }
}

#[test]
fn diagnostic_none_without_explicit_selection() {
    let service = test_service();
    // 只有默认、无显式选择：即便走默认回落也不应打扰用户
    mk_profile(&service, "Claude Default", &["claude"], None, false, true);
    let (_resolved, diag) = service.resolve_launch_profile_with_diagnostic(
        None,
        None,
        None,
        Some("claude"),
        Some("local"),
    );
    assert!(diag.is_none());
}

#[test]
fn per_cli_defaults_apply_yolo_independently() {
    // 印证用户想要的用法：codex 默认开 YOLO、claude 默认关，各自独立生效、互不干扰。
    let service = test_service();
    mk_profile(&service, "Codex Default", &["codex"], None, true, true);
    mk_profile(&service, "Claude Default", &["claude"], None, false, true);
    let (codex_res, codex_diag) = service.resolve_launch_profile_with_diagnostic(
        None,
        None,
        None,
        Some("codex"),
        Some("local"),
    );
    let (claude_res, claude_diag) = service.resolve_launch_profile_with_diagnostic(
        None,
        None,
        None,
        Some("claude"),
        Some("local"),
    );
    assert_eq!(codex_res.map(|profile| profile.yolo_mode), Some(true));
    assert_eq!(claude_res.map(|profile| profile.yolo_mode), Some(false));
    assert!(codex_diag.is_none() && claude_diag.is_none());
}

#[test]
fn resolve_profile_none_selection_skips_all_provider_fallbacks() {
    let service = test_service();
    let profile = service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Profile".into()),
            alias: None,
            description: None,
            provider_id: Some("profile-provider".into()),
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: Vec::new(),
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            is_default: false,
        })
        .unwrap();
    let workspace = workspace(&profile.id);
    let request = LaunchProfilePreviewRequest {
        profile_id: Some(profile.id),
        use_system_default: false,
        workspace_name: Some(workspace.name.clone()),
        project_id: None,
        provider_id: Some("explicit-provider".into()),
        provider_account_id: None,
        model_id: None,
        provider_selection: LaunchProviderSelection::None,
        cli_tool: None,
        runtime_kind: None,
    };

    let resolution = service.resolve_profile(
        &request,
        &[workspace],
        &[provider("explicit-provider"), provider("profile-provider")],
        &SharedMcpConfig::default(),
        &HashMap::new(),
    );

    assert_eq!(resolution.provider_id, None);
    assert_eq!(resolution.provider_name, None);
    assert!(!resolution.degraded);
}

#[test]
fn resolve_profile_system_default_ignores_custom_default_profile() {
    let service = test_service();
    service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Custom Default".into()),
            alias: None,
            description: None,
            provider_id: Some("profile-provider".into()),
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: Vec::new(),
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            is_default: true,
        })
        .unwrap();
    let mut workspace = Workspace::new("workspace".to_string(), Some("/tmp/workspace".into()));
    workspace.provider_id = Some("workspace-provider".into());
    let request = LaunchProfilePreviewRequest {
        profile_id: None,
        use_system_default: true,
        workspace_name: Some(workspace.name.clone()),
        project_id: None,
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        provider_selection: LaunchProviderSelection::Inherit,
        cli_tool: None,
        runtime_kind: None,
    };

    let resolution = service.resolve_profile(
        &request,
        &[workspace],
        &[provider("profile-provider"), provider("workspace-provider")],
        &SharedMcpConfig::default(),
        &HashMap::new(),
    );

    assert_eq!(resolution.profile_id, None);
    assert_eq!(resolution.profile_name.as_deref(), Some("System Default"));
    assert_eq!(resolution.provider_id, None);
    assert!(!resolution.degraded);
}

#[test]
fn full_preview_inherits_workspace_provider_without_a_matching_profile() {
    let service = test_service();
    let mut workspace = Workspace::new("workspace".to_string(), Some("/tmp/workspace".into()));
    workspace.provider_id = Some("workspace-provider".into());
    let request = LaunchProfilePreviewRequest {
        profile_id: None,
        use_system_default: false,
        workspace_name: Some(workspace.name.clone()),
        project_id: None,
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        provider_selection: LaunchProviderSelection::Inherit,
        cli_tool: Some("claude".into()),
        runtime_kind: Some("local".into()),
    };

    let workspaces = [workspace];
    let providers = [provider("workspace-provider")];
    let resolution = service.resolve_profile(
        &request,
        &workspaces,
        &providers,
        &SharedMcpConfig::default(),
        &HashMap::new(),
    );

    assert_eq!(resolution.profile_id, None);
    assert_eq!(resolution.provider_id, None);
    assert_eq!(resolution.provider_name, None);
    assert!(!resolution.degraded);

    let projected = service
        .resolve_profile_with_provider(
            &request,
            &workspaces,
            &providers,
            None,
            &SharedMcpConfig::default(),
            &HashMap::new(),
            &CliToolRegistry::with_builtin_adapters(),
        )
        .unwrap();
    assert_eq!(projected.provider_id.as_deref(), Some("workspace-provider"));
    assert_eq!(
        projected.provider_name.as_deref(),
        Some("workspace-provider")
    );
}

#[test]
fn resolve_profile_system_default_without_workspace_includes_core_skills() {
    let service = test_service();
    let request = LaunchProfilePreviewRequest {
        profile_id: None,
        use_system_default: true,
        workspace_name: None,
        project_id: None,
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        provider_selection: LaunchProviderSelection::Inherit,
        cli_tool: Some("codex".into()),
        runtime_kind: None,
    };

    let resolution = service.resolve_profile(
        &request,
        &[],
        &[],
        &SharedMcpConfig::default(),
        &HashMap::new(),
    );

    assert!(resolution
        .skills
        .iter()
        .any(|skill| skill.id == "builtin:ccpanes-launch-task"));
    assert!(resolution
        .skills
        .iter()
        .any(|skill| skill.id == "builtin:ccpanes-dispatch-task"));
    assert!(resolution
        .skills
        .iter()
        .any(|skill| skill.id == "builtin:ccpanes-codex" && skill.enabled));
    assert!(resolution
        .skills
        .iter()
        .any(|skill| skill.id == "builtin:ccpanes-memory-dual-write"));
    // 默认 core 已瘦身，不再包含 workspace
    assert!(!resolution
        .skills
        .iter()
        .any(|skill| skill.id == "builtin:ccpanes-workspace"));
    assert!(!resolution.skills.is_empty());
}

#[test]
fn bundled_session_prompt_names_follow_the_effective_skill_policy() {
    assert_eq!(
        LaunchProfileService::bundled_skill_names_for_session_prompt(None),
        vec![
            "launch-task",
            "dispatch-task",
            "codex",
            "dispatch-todos",
            "browse-sessions",
            "memory-dual-write",
            "mcp-guide",
            "admin",
        ]
    );

    let service = test_service();
    let mut profile = service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Portable worker".into()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["grok".into()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                mode: LaunchProfileSkillMode::Custom,
                enabled_skill_ids: vec![
                    "builtin:ccpanes-dispatch-task".into(),
                    "profile:review".into(),
                ],
                ..Default::default()
            },
            native_overrides: Default::default(),
            is_default: false,
        })
        .unwrap();

    assert_eq!(
        LaunchProfileService::bundled_skill_names_for_session_prompt(Some(&profile)),
        vec!["dispatch-task"]
    );
    profile.skill_policy.target = "native".to_string();
    assert!(
        LaunchProfileService::bundled_skill_names_for_session_prompt(Some(&profile)).is_empty()
    );
}

#[test]
fn resolve_profile_picks_default_for_requested_cli_tool() {
    let service = test_service();
    service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Claude Default".into()),
            alias: None,
            description: None,
            provider_id: Some("claude-provider".into()),
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["claude".into()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            is_default: true,
        })
        .unwrap();
    service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Codex Default".into()),
            alias: None,
            description: None,
            provider_id: Some("codex-provider".into()),
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["codex".into()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            is_default: true,
        })
        .unwrap();
    let providers = vec![provider("claude-provider"), provider("codex-provider")];

    let codex_resolution = service.resolve_profile(
        &LaunchProfilePreviewRequest {
            profile_id: None,
            use_system_default: false,
            workspace_name: None,
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("codex".into()),
            runtime_kind: None,
        },
        &[],
        &providers,
        &SharedMcpConfig::default(),
        &HashMap::new(),
    );
    let claude_resolution = service.resolve_profile(
        &LaunchProfilePreviewRequest {
            profile_id: None,
            use_system_default: false,
            workspace_name: None,
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("claude".into()),
            runtime_kind: None,
        },
        &[],
        &providers,
        &SharedMcpConfig::default(),
        &HashMap::new(),
    );

    assert_eq!(
        codex_resolution.profile_name.as_deref(),
        Some("Codex Default")
    );
    assert_eq!(
        claude_resolution.profile_name.as_deref(),
        Some("Claude Default")
    );
    assert_eq!(
        service
            .list_profiles()
            .iter()
            .filter(|profile| profile.is_default)
            .count(),
        2
    );
}

#[test]
fn migration_drops_runtime_and_keeps_one_default_per_cli() {
    // 旧数据：同一个 codex 按运行位置各存了一份默认，外加一份不限运行位置的普通配置
    let raw = |name: &str, runtime: Option<&str>, is_default: bool| LaunchProfile {
        launch_commands: Default::default(),
        id: name.to_string(),
        name: name.to_string(),
        alias: None,
        description: None,
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        adapter_options: Default::default(),
        target_tools: vec!["codex".into()],
        target_runtime: runtime.map(str::to_string),
        yolo_mode: false,
        mcp_policy: Default::default(),
        skill_policy: Default::default(),
        native_overrides: Default::default(),
        is_default,
        created_at: String::new(),
        updated_at: String::new(),
    };
    let mut config = LaunchProfileConfig {
        profiles: vec![
            raw("wsl-default", Some("wsl"), true),
            raw("local-default", Some("local"), true),
            raw("plain", None, false),
        ],
        ..Default::default()
    };

    assert!(LaunchProfileService::migrate_to_runtime_agnostic(
        &mut config
    ));
    assert!(config
        .profiles
        .iter()
        .all(|profile| profile.target_runtime.is_none()));
    let defaults: Vec<&str> = config
        .profiles
        .iter()
        .filter(|profile| profile.is_default)
        .map(|profile| profile.id.as_str())
        .collect();
    // 本机那份优先于 WSL 那份
    assert_eq!(defaults, vec!["local-default"]);
    // 幂等：再跑一遍无改动
    assert!(!LaunchProfileService::migrate_to_runtime_agnostic(
        &mut config
    ));
}

#[test]
fn saved_profiles_never_carry_a_runtime() {
    let service = test_service();
    let profile = mk_profile(
        &service,
        "Codex Local",
        &["codex"],
        Some("wsl"),
        false,
        false,
    );
    assert!(profile.target_runtime.is_none());
}

#[test]
fn resolve_profile_ignores_workspace_profile_when_cli_tool_does_not_match() {
    let service = test_service();
    let claude_profile = service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Claude Workspace".into()),
            alias: None,
            description: None,
            provider_id: Some("claude-provider".into()),
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["claude".into()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            is_default: false,
        })
        .unwrap();
    service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Codex Default".into()),
            alias: None,
            description: None,
            provider_id: Some("codex-provider".into()),
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["codex".into()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            is_default: true,
        })
        .unwrap();
    let workspace = workspace(&claude_profile.id);

    let resolution = service.resolve_profile(
        &LaunchProfilePreviewRequest {
            profile_id: None,
            use_system_default: false,
            workspace_name: Some(workspace.name.clone()),
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("codex".into()),
            runtime_kind: None,
        },
        &[workspace],
        &[provider("claude-provider"), provider("codex-provider")],
        &SharedMcpConfig::default(),
        &HashMap::new(),
    );

    assert_eq!(resolution.provider_id, None);
    assert!(resolution.degraded);
    assert!(resolution
        .warnings
        .iter()
        .any(|warning| warning.contains("not compatible with codex")));
}

#[test]
fn disabled_mcp_policy_does_not_resolve_or_inject_shared_mcp() {
    let service = test_service();
    let profile = service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("No MCP".into()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["codex".into()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: crate::models::launch_profile::LaunchProfileMcpPolicy {
                mode: LaunchProfileMcpMode::Disabled,
                ..Default::default()
            },
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            is_default: false,
        })
        .unwrap();
    let shared_config = shared_mcp_config();
    let running = HashMap::from([(
        "context7".to_string(),
        "http://127.0.0.1:3100/mcp".to_string(),
    )]);

    let resolution = service.resolve_profile(
        &LaunchProfilePreviewRequest {
            profile_id: Some(profile.id.clone()),
            use_system_default: false,
            workspace_name: None,
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("codex".into()),
            runtime_kind: None,
        },
        &[],
        &[],
        &shared_config,
        &running,
    );
    let injected = service.resolve_shared_mcp_urls_for_profile(
        Some(&profile.id),
        None,
        Some("codex"),
        None,
        running,
    );

    assert!(resolution.mcp_servers.is_empty());
    assert!(injected.is_empty());
}

#[test]
fn core_skill_policy_respects_disabled_builtin_ids() {
    let service = test_service();
    let profile = service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Core minus one".into()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["codex".into()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                mode: LaunchProfileSkillMode::Core,
                disabled_skill_ids: vec!["builtin:ccpanes-launch-task".into()],
                ..Default::default()
            },
            native_overrides: Default::default(),
            is_default: false,
        })
        .unwrap();

    let resolution = service.resolve_profile(
        &LaunchProfilePreviewRequest {
            profile_id: Some(profile.id),
            use_system_default: false,
            workspace_name: None,
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("codex".into()),
            runtime_kind: None,
        },
        &[],
        &[],
        &SharedMcpConfig::default(),
        &HashMap::new(),
    );

    assert!(!resolution
        .skills
        .iter()
        .any(|skill| skill.id == "builtin:ccpanes-launch-task"));
    // workspace 已移出默认 core，断言为不存在
    assert!(!resolution
        .skills
        .iter()
        .any(|skill| skill.id == "builtin:ccpanes-workspace"));
    // 其他默认 core skill 仍然存在
    assert!(resolution
        .skills
        .iter()
        .any(|skill| skill.id == "builtin:ccpanes-memory-dual-write"));
}

#[test]
fn profile_skill_policy_resolves_and_builds_session_prompt() {
    let service = test_service();
    let profile = service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Profile Skill".into()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["codex".into()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                mode: LaunchProfileSkillMode::Custom,
                enabled_skill_ids: vec!["profile:review-guard".into()],
                profile_skills: vec![crate::models::launch_profile::LaunchProfileSkill {
                    id: "review-guard".into(),
                    name: "Review Guard".into(),
                    description: Some("Check risky changes first".into()),
                    content: "Prioritize regressions and missing tests.".into(),
                }],
                ..Default::default()
            },
            native_overrides: Default::default(),
            is_default: false,
        })
        .unwrap();

    let resolution = service.resolve_profile(
        &LaunchProfilePreviewRequest {
            profile_id: Some(profile.id.clone()),
            use_system_default: false,
            workspace_name: None,
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("codex".into()),
            runtime_kind: None,
        },
        &[],
        &[],
        &SharedMcpConfig::default(),
        &HashMap::new(),
    );
    let prompt = service
        .session_skill_prompt_for_profile(Some(&profile))
        .expect("profile skill prompt");

    assert!(resolution.skills.iter().any(|skill| {
        skill.id == "profile:review-guard" && skill.source == "profile" && skill.enabled
    }));
    assert!(prompt.contains("<ccpanes-launch-profile-skills>"));
    assert!(prompt.contains("Review Guard"));
    assert!(prompt.contains("Prioritize regressions and missing tests."));
}

#[test]
fn selected_user_skill_resolves_and_injects_session_prompt() {
    let service = test_service();
    let user_skill_service = UserSkillService::new(service.user_skills_dir.clone());
    user_skill_service
        .write_skill(
            &crate::services::InstalledUserSkill {
                id: "frontend-design".into(),
                name: "frontend-design".into(),
                description: Some("Improve frontend hierarchy".into()),
                category: Some("design-visual".into()),
                tags: vec!["design".into()],
                version: "1.0.0".into(),
                license: Some("MIT".into()),
                homepage_url: None,
                source_url: Some("https://example.com/frontend-design.md".into()),
                content_sha256: "sha".into(),
                installed_at: "2026-05-12T00:00:00Z".into(),
                file_path: None,
                provenance: None,
                gone: false,
            },
            "Use layout, spacing, and typography deliberately.",
        )
        .unwrap();

    let profile = service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Design Skills".into()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["codex".into()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                mode: LaunchProfileSkillMode::Custom,
                enabled_skill_ids: vec!["user:frontend-design".into()],
                ..Default::default()
            },
            native_overrides: Default::default(),
            is_default: false,
        })
        .unwrap();

    let resolution = service.resolve_profile(
        &LaunchProfilePreviewRequest {
            profile_id: Some(profile.id.clone()),
            use_system_default: false,
            workspace_name: None,
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("codex".into()),
            runtime_kind: None,
        },
        &[],
        &[],
        &SharedMcpConfig::default(),
        &HashMap::new(),
    );
    let prompt = service
        .session_skill_prompt_for_profile(Some(&profile))
        .expect("user skill prompt");

    assert!(resolution.skills.iter().any(|skill| {
        skill.id == "user:frontend-design" && skill.source == "user" && skill.enabled
    }));
    assert!(prompt.contains("frontend-design"));
    assert!(prompt.contains("Use layout, spacing, and typography deliberately."));
}

#[test]
fn include_external_claude_skills_false_excludes_claude_skills() {
    let temp = tempfile::tempdir().unwrap();
    let claude_root = temp.path().join("claude").join("skills");
    write_external_skill(
        &claude_root,
        "rust-patterns",
        "---\nname: Rust Patterns\n---\nUse Rust.",
    );
    // 没有启动档开关的来源（pi）只在资源库里列出，不进启动档的解析结果
    let pi_root = temp.path().join("pi").join("skills");
    write_external_skill(&pi_root, "pi-only", "# Pi only");
    let service = test_service_with_external_roots(
        vec![
            ("claude".to_string(), claude_root),
            ("pi".to_string(), pi_root),
        ],
        Some(temp.path().join("plugins")),
    );
    let profile = service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("No Claude Skills".into()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["claude".into()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                include_external_claude_skills: false,
                ..Default::default()
            },
            native_overrides: Default::default(),
            is_default: false,
        })
        .unwrap();

    let resolution = service.resolve_profile(
        &LaunchProfilePreviewRequest {
            profile_id: Some(profile.id),
            use_system_default: false,
            workspace_name: None,
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("claude".into()),
            runtime_kind: None,
        },
        &[],
        &[],
        &SharedMcpConfig::default(),
        &HashMap::new(),
    );

    assert!(!resolution
        .skills
        .iter()
        .any(|skill| skill.source.starts_with("external_")));
}

#[test]
fn custom_policy_only_resolves_selected_external_skill() {
    let temp = tempfile::tempdir().unwrap();
    let claude_root = temp.path().join("claude").join("skills");
    write_external_skill(&claude_root, "rust-patterns", "# Rust Patterns");
    write_external_skill(&claude_root, "frontend-ui", "# Frontend UI");
    let service = test_service_with_external_roots(
        vec![("claude".to_string(), claude_root)],
        Some(temp.path().join("plugins")),
    );
    let profile = service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Selected External".into()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["claude".into()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                mode: LaunchProfileSkillMode::Custom,
                enabled_skill_ids: vec!["claude:rust-patterns".into()],
                ..Default::default()
            },
            native_overrides: Default::default(),
            is_default: false,
        })
        .unwrap();

    let resolution = service.resolve_profile(
        &LaunchProfilePreviewRequest {
            profile_id: Some(profile.id),
            use_system_default: false,
            workspace_name: None,
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("claude".into()),
            runtime_kind: None,
        },
        &[],
        &[],
        &SharedMcpConfig::default(),
        &HashMap::new(),
    );

    assert!(resolution
        .skills
        .iter()
        .any(|skill| skill.id == "claude:rust-patterns"));
    assert!(!resolution
        .skills
        .iter()
        .any(|skill| skill.id == "claude:frontend-ui"));
}

#[test]
fn disabled_external_skill_id_is_excluded_in_core_mode() {
    let temp = tempfile::tempdir().unwrap();
    let claude_root = temp.path().join("claude").join("skills");
    write_external_skill(&claude_root, "rust-patterns", "# Rust Patterns");
    write_external_skill(&claude_root, "frontend-ui", "# Frontend UI");
    let service = test_service_with_external_roots(
        vec![("claude".to_string(), claude_root)],
        Some(temp.path().join("plugins")),
    );
    let profile = service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Disable One External".into()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["claude".into()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                disabled_skill_ids: vec!["claude:frontend-ui".into()],
                ..Default::default()
            },
            native_overrides: Default::default(),
            is_default: false,
        })
        .unwrap();

    let resolution = service.resolve_profile(
        &LaunchProfilePreviewRequest {
            profile_id: Some(profile.id),
            use_system_default: false,
            workspace_name: None,
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("claude".into()),
            runtime_kind: None,
        },
        &[],
        &[],
        &SharedMcpConfig::default(),
        &HashMap::new(),
    );

    assert!(resolution
        .skills
        .iter()
        .any(|skill| skill.id == "claude:rust-patterns"));
    assert!(!resolution
        .skills
        .iter()
        .any(|skill| skill.id == "claude:frontend-ui"));
}

#[test]
fn custom_external_skill_prompt_appends_allowed_skills() {
    let temp = tempfile::tempdir().unwrap();
    let claude_root = temp.path().join("claude").join("skills");
    write_external_skill(
        &claude_root,
        "rust-patterns",
        "---\nname: Idiomatic Rust\ndescription: Prefer type-safe Rust\n---\nFull content is not embedded.",
    );
    let service = test_service_with_external_roots(
        vec![("claude".to_string(), claude_root)],
        Some(temp.path().join("plugins")),
    );
    let profile = service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Allowed External".into()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["claude".into()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                mode: LaunchProfileSkillMode::Custom,
                enabled_skill_ids: vec!["claude:rust-patterns".into()],
                ..Default::default()
            },
            native_overrides: Default::default(),
            is_default: false,
        })
        .unwrap();

    let prompt = service
        .session_skill_prompt_for_profile(Some(&profile))
        .expect("allowed skills prompt");

    assert!(prompt.contains("<allowed-skills>"));
    assert!(prompt.contains("- Idiomatic Rust (Prefer type-safe Rust)"));
    assert!(!prompt.contains("Full content is not embedded."));
}
