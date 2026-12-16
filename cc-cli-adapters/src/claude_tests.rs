use super::*;
use std::path::PathBuf;
use tempfile::tempdir;

/// 内置 skill 以插件目录形式按会话挂载，不复制任何东西到 ~/.claude/skills。
#[test]
fn build_command_mounts_skills_as_plugin_dirs() {
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some("/test-bin/claude"));
    ctx.skill_mount_paths = vec![
        "/ccpanes/builtin".to_string(),
        "  ".to_string(),
        "/ccpanes/extra".to_string(),
    ];

    let result = adapter.build_command(&ctx).expect("build command");
    let mounts: Vec<&String> = result
        .args
        .iter()
        .enumerate()
        .filter(|(index, _)| *index > 0 && result.args[index - 1] == "--plugin-dir")
        .map(|(_, value)| value)
        .collect();

    assert_eq!(
        mounts,
        vec!["/ccpanes/builtin", "/ccpanes/extra"],
        "blank entries must be skipped"
    );
}

/// docs/110 批 3：隔离时传 `--strict-mcp-config`（MCP 全关、没有 `--mcp-config` 时也传），
/// 不隔离时不传。
#[test]
fn strict_mcp_config_follows_isolation() {
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some("/test-bin/claude"));
    let strict = |ctx: &CliAdapterContext| {
        adapter
            .build_command(ctx)
            .unwrap()
            .args
            .iter()
            .any(|arg| arg == "--strict-mcp-config")
    };
    assert!(!strict(&ctx));
    ctx.disable_unlisted_mcp_servers = true;
    assert!(strict(&ctx), "skip_mcp + isolation still means strict");
    let args = adapter.build_command(&ctx).unwrap().args;
    let flag = args.iter().position(|arg| arg == "--strict-mcp-config");
    let prompt = args.iter().position(|arg| arg == "hello");
    assert!(flag < prompt, "flag must come before the prompt");
}

#[test]
fn isolation_only_admits_allowed_user_servers() {
    let mut ctx = test_context(None);
    assert!(ClaudeAdapter::user_server_allowed(&ctx, "anything"));
    ctx.disable_unlisted_mcp_servers = true;
    ctx.allowed_mcp_server_ids = vec!["kept".to_string()];
    assert!(ClaudeAdapter::user_server_allowed(&ctx, "kept"));
    assert!(!ClaudeAdapter::user_server_allowed(&ctx, "dropped"));
}

#[test]
fn build_command_without_skill_mounts_emits_no_plugin_dir() {
    let adapter = ClaudeAdapter::new();
    let ctx = test_context(Some("/test-bin/claude"));
    let result = adapter.build_command(&ctx).expect("build command");
    assert!(!result.args.iter().any(|arg| arg == "--plugin-dir"));
}

fn test_context(executable_override: Option<&str>) -> CliAdapterContext {
    CliAdapterContext {
        session_id: "test-session".to_string(),
        project_path: "/tmp/project".to_string(),
        workspace_path: None,
        provider: None,
        executable_override: executable_override.map(str::to_string),
        adapter_options: Default::default(),
        resume_id: None,
        issued_session_id: Some("issued-session".to_string()),
        skip_mcp: true,
        skip_ccpanes_mcp: false,
        yolo_mode: false,
        append_system_prompt: None,
        initial_prompt: Some("hello".to_string()),
        orchestrator_port: None,
        orchestrator_token: None,
        launch_id: None,
        data_dir: std::env::temp_dir(),
        shared_mcp_urls: HashMap::new(),
        shared_mcp_stdio: Default::default(),
        shared_mcp_remote: Default::default(),
        hub_covered_mcp_servers: Vec::new(),
        allowed_mcp_server_ids: Vec::new(),
        disable_unlisted_mcp_servers: false,
        skill_mount_paths: Vec::new(),
        workspace_mcp_servers: Default::default(),
    }
}

#[test]
fn sync_project_hooks_aborts_on_corrupted_settings_without_overwriting() {
    let dir = tempdir().unwrap();
    let project_path = dir.path();
    let hook_binary = project_path.join("cc-panes-cli-hook");
    fs::write(&hook_binary, b"hook").unwrap();
    let settings_path = project_path.join(".claude").join("settings.local.json");
    fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
    // 半截 JSON（模拟并发写坏/手改坏）——绝不能被静默重置成 {}
    let corrupted = "{ \"permissions\": { \"allow\": [\"Bash\"";
    fs::write(&settings_path, corrupted).unwrap();

    let adapter = ClaudeAdapter::new();
    let result = adapter.sync_project_hooks(project_path, Some(&hook_binary), &HashMap::new());

    assert!(result.is_err(), "corrupted settings must abort the sync");
    assert_eq!(
        fs::read_to_string(&settings_path).unwrap(),
        corrupted,
        "user settings file must be left untouched"
    );
}

#[test]
fn sync_project_hooks_writes_settings_and_reports_status() {
    let dir = tempdir().unwrap();
    let project_path = dir.path();
    let hook_binary = project_path.join("cc-panes-cli-hook");
    fs::write(&hook_binary, b"hook").unwrap();

    let adapter = ClaudeAdapter::new();
    let desired = HashMap::from([
        ("session-inject".to_string(), true),
        ("plan-archive".to_string(), false),
        // 阶段 2 新 hook 默认在 sync 中视为 enabled（HOOK_DEFS::iter 默认 true）；
        // 这里显式列出仅为可读性
        ("session-resume-inject".to_string(), true),
        ("state-prompt-before".to_string(), false),
        ("state-tool-before".to_string(), false),
        ("state-turn-end".to_string(), false),
        ("state-before-compact".to_string(), false),
        ("state-waiting-input".to_string(), false),
        ("state-error".to_string(), false),
        ("state-session-end".to_string(), false),
    ]);

    adapter
        .sync_project_hooks(project_path, Some(&hook_binary), &desired)
        .unwrap();

    let settings_path = project_path.join(".claude").join("settings.local.json");
    let content = fs::read_to_string(settings_path).unwrap();
    // session-init / session-resume 子命令出现
    assert!(content.contains("session-init"));
    assert!(content.contains("session-resume"));
    // 存在性守卫按宿主平台生成:Windows 是 if exist,Unix 是 if [ -x
    if cfg!(windows) {
        assert!(content.contains("if exist"));
    } else {
        assert!(content.contains("if [ -x"));
    }
    // tool-after（旧 plan-archive 重命名）不出现，因为被 desired 关闭
    assert!(!content.contains("tool-after"));

    let statuses = adapter.get_project_hook_statuses(project_path).unwrap();
    let session = statuses
        .iter()
        .find(|status| status.name == "session-inject")
        .unwrap();
    let plan = statuses
        .iter()
        .find(|status| status.name == "plan-archive")
        .unwrap();
    assert!(session.enabled);
    assert!(!plan.enabled);
    assert!(session.supported);
    assert!(plan.supported);
}

#[test]
fn unattended_permission_request_hook_is_registered_synchronously() {
    let dir = tempdir().unwrap();
    let project_path = dir.path();
    let hook_binary = project_path.join("cc-panes-cli-hook");
    fs::write(&hook_binary, b"hook").unwrap();

    ClaudeAdapter::new()
        .sync_project_hooks(project_path, Some(&hook_binary), &HashMap::new())
        .unwrap();

    let settings: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(project_path.join(".claude/settings.local.json")).unwrap(),
    )
    .unwrap();
    let hook = &settings["hooks"]["PermissionRequest"][0]["hooks"][0];
    assert_eq!(hook["async"], false);
    assert!(hook["command"]
        .as_str()
        .is_some_and(|command| command.contains("permission-request")));
}

#[test]
fn sync_project_hooks_upgrades_legacy_command_and_preserves_user_hook() {
    let dir = tempdir().unwrap();
    let project_path = dir.path();
    let hook_binary = project_path.join("cc-panes-cli-hook");
    fs::write(&hook_binary, b"hook").unwrap();
    let settings_path = project_path.join(".claude").join("settings.local.json");
    fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
    fs::write(
        &settings_path,
        serde_json::to_string_pretty(&serde_json::json!({
            "hooks": {
                "SessionStart": [
                    {
                        "matcher": "startup|resume",
                        "hooks": [{
                            "type": "command",
                            "command": format!("\"{}\" session-init", hook_binary.display())
                        }]
                    },
                    {
                        "matcher": "startup",
                        "hooks": [{"type": "command", "command": "user-context-hook"}]
                    }
                ]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let mut desired = HOOK_DEFS
        .iter()
        .map(|def| (def.name.to_string(), false))
        .collect::<HashMap<_, _>>();
    desired.insert("session-inject".to_string(), true);
    ClaudeAdapter::new()
        .sync_project_hooks(project_path, Some(&hook_binary), &desired)
        .unwrap();

    let content = fs::read_to_string(settings_path).unwrap();
    if cfg!(windows) {
        assert!(content.contains("if exist"));
    } else {
        assert!(content.contains("if [ -x"));
    }
    assert!(content.contains("user-context-hook"));
    let settings: serde_json::Value = serde_json::from_str(&content).unwrap();
    assert_eq!(
        settings["hooks"]["SessionStart"].as_array().unwrap().len(),
        2
    );
}

#[test]
fn clear_session_start_is_installed_and_legacy_resume_matcher_is_replaced() {
    let dir = tempdir().unwrap();
    let binary = dir.path().join("cc-panes-cli-hook");
    fs::write(&binary, "fixture").unwrap();
    let settings_path = dir.path().join(".claude/settings.local.json");
    fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
    fs::write(
        &settings_path,
        serde_json::json!({"hooks": {"SessionStart": [
            {"matcher": "resume|compact", "hooks": [{"type": "command",
                "command": format!("\"{}\" session-resume", binary.display())}]},
            {"matcher": "clear", "hooks": [{"type": "command", "command": "user-clear-hook"}]}
        ]}})
        .to_string(),
    )
    .unwrap();
    let adapter = ClaudeAdapter::new();
    adapter
        .sync_project_hooks(dir.path(), Some(&binary), &HashMap::new())
        .unwrap();
    adapter
        .sync_project_hooks(dir.path(), Some(&binary), &HashMap::new())
        .unwrap();
    let settings: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(settings_path).unwrap()).unwrap();
    let entries = settings["hooks"]["SessionStart"].as_array().unwrap();
    let resume: Vec<_> = entries
        .iter()
        .filter(|entry| entry["hooks"].to_string().contains("session-resume"))
        .collect();
    assert_eq!(resume.len(), 1);
    assert_eq!(resume[0]["matcher"], "resume|compact|clear");
    assert!(entries
        .iter()
        .any(|entry| entry["hooks"].to_string().contains("user-clear-hook")));
    assert_eq!(
        adapter
            .map_cc_pane_event(&CcPaneEvent::SessionResume)
            .unwrap()
            .matcher
            .as_deref(),
        Some("resume|compact|clear")
    );
}

// 旧五类 matcher（含 idle_prompt）的存量条目必须被 sync 识别为我们的并
// 升级替换成两类，而不是新旧并存——否则 idle_prompt 继续误报「需要你
// 输入」，grok 经 Claude 兼容层执行同一份 hooks 时同样中招。
#[test]
fn sync_project_hooks_upgrades_legacy_waiting_input_matcher() {
    let dir = tempdir().unwrap();
    let project_path = dir.path();
    let hook_binary = dir.path().join("cc-panes-cli-hook");
    fs::write(&hook_binary, "bin").unwrap();
    let settings_path = project_path.join(".claude").join("settings.local.json");
    fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
    fs::write(
        &settings_path,
        serde_json::to_string_pretty(&serde_json::json!({
            "hooks": {
                "Notification": [{
                    "matcher": "permission_prompt|elicitation_dialog|elicitation_complete|elicitation_response|idle_prompt",
                    "hooks": [{
                        "type": "command",
                        "command": format!("\"{}\" waiting-input", hook_binary.display())
                    }]
                }]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let mut desired = HOOK_DEFS
        .iter()
        .map(|def| (def.name.to_string(), false))
        .collect::<HashMap<_, _>>();
    desired.insert("state-waiting-input".to_string(), true);
    ClaudeAdapter::new()
        .sync_project_hooks(project_path, Some(&hook_binary), &desired)
        .unwrap();

    let settings: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(settings_path).unwrap()).unwrap();
    let notifications = settings["hooks"]["Notification"].as_array().unwrap();
    assert_eq!(notifications.len(), 1, "旧条目应被替换而不是并存");
    assert_eq!(
        notifications[0]["matcher"].as_str().unwrap(),
        "permission_prompt|elicitation_dialog"
    );
}

#[test]
fn cleanup_project_hooks_removes_only_ccpanes_entries() {
    let dir = tempdir().unwrap();
    let settings_path = dir.path().join(".claude").join("settings.local.json");
    fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
    fs::write(
        &settings_path,
        serde_json::to_string_pretty(&serde_json::json!({
            "hooks": {
                "SessionStart": [
                    {
                        "matcher": "startup|resume",
                        "hooks": [{"type": "command", "command": "\"/opt/cc-panes-cli-hook\" session-init"}]
                    },
                    {
                        "matcher": "startup",
                        "hooks": [{"type": "command", "command": "user-context-hook"}]
                    }
                ]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let changed = ClaudeAdapter::new()
        .cleanup_project_hooks(dir.path())
        .unwrap();

    assert_eq!(changed, vec![settings_path.clone()]);
    let content = fs::read_to_string(settings_path).unwrap();
    assert!(!content.contains("cc-panes-cli-hook"));
    assert!(content.contains("user-context-hook"));
}

#[test]
fn build_command_uses_executable_override_without_resolving_claude() {
    let adapter = ClaudeAdapter::new();
    let ctx = test_context(Some(r"C:\Tools\claude-wrapper.exe"));

    let result = adapter.build_command(&ctx).unwrap();

    assert_eq!(result.command, r"C:\Tools\claude-wrapper.exe");
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "--session-id" && pair[1] == "issued-session"));
    assert_eq!(
        &result.args[result.args.len() - 2..],
        ["--".to_string(), "hello".to_string()]
    );
}

#[test]
fn build_command_injects_model_before_session_and_prompt() {
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some(r"C:\Tools\claude.exe"));
    ctx.resume_id = Some("session-123".to_string());
    ctx.adapter_options.insert(
        "__ccpanesModelId".to_string(),
        serde_json::json!("claude-sonnet-4-6"),
    );

    let result = adapter.build_command(&ctx).unwrap();

    let model_pos = result
        .args
        .windows(2)
        .position(|pair| pair[0] == "--model" && pair[1] == "claude-sonnet-4-6")
        .expect("model argument present");
    let resume_pos = result
        .args
        .iter()
        .position(|arg| arg == "--resume")
        .expect("resume argument present");
    let prompt_pos = result
        .args
        .iter()
        .position(|arg| arg == "--")
        .expect("prompt separator present");
    assert!(model_pos < resume_pos);
    assert!(resume_pos < prompt_pos);
}

#[test]
fn managed_settings_appends_context_size_suffix_to_anthropic_model() {
    // Provider 模型配 `contextSize: "1m"` 时，managed_settings 里 ANTHROPIC_MODEL 必须
    // 变成 `"<model>[1m]"`——否则 Claude Code 不认这个 model 强制 200k + 报错。
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = managed_provider_context(
        dir.path(),
        serde_json::json!({
            "ANTHROPIC_API_KEY": "k",
            "ANTHROPIC_BASE_URL": "https://p.test",
        }),
    );
    ctx.adapter_options.insert(
        "__ccpanesModelId".to_string(),
        serde_json::json!("MiniMax-M3-highspeed"),
    );
    ctx.adapter_options
        .insert("__ccpanesContextSize".to_string(), serde_json::json!("1m"));

    let result = adapter.build_command(&ctx).unwrap();
    let settings = managed_settings(&result);

    // ANTHROPIC_MODEL 必须带 [1m] 后缀；CLAUDE_CODE_SUBAGENT_MODEL 同样
    assert_eq!(
        settings.pointer("/env/ANTHROPIC_MODEL"),
        Some(&serde_json::json!("MiniMax-M3-highspeed[1m]"))
    );
    assert_eq!(
        settings.pointer("/env/CLAUDE_CODE_SUBAGENT_MODEL"),
        Some(&serde_json::json!("MiniMax-M3-highspeed[1m]"))
    );
}

#[test]
fn managed_settings_skips_suffix_for_baseline_or_custom_context_size() {
    // 200k / 空 / "custom" 都不拼后缀——和 ccpanel 行为对齐
    for (size, label) in [
        (Some("200k"), "baseline"),
        (Some("custom"), "custom"),
        (None, "missing"),
    ] {
        let dir = tempdir().unwrap();
        let adapter = ClaudeAdapter::new();
        let mut ctx = managed_provider_context(
            dir.path(),
            serde_json::json!({
                "ANTHROPIC_API_KEY": "k",
                "ANTHROPIC_BASE_URL": "https://p.test",
            }),
        );
        ctx.adapter_options.insert(
            "__ccpanesModelId".to_string(),
            serde_json::json!("MiniMax-M3-highspeed"),
        );
        if let Some(s) = size {
            ctx.adapter_options
                .insert("__ccpanesContextSize".to_string(), serde_json::json!(s));
        }

        let result = adapter.build_command(&ctx).unwrap();
        let settings = managed_settings(&result);
        assert_eq!(
            settings.pointer("/env/ANTHROPIC_MODEL"),
            Some(&serde_json::json!("MiniMax-M3-highspeed")),
            "case={label} size={size:?}: must NOT append suffix"
        );
    }
}

#[test]
fn build_command_overrides_user_routing_with_managed_provider_settings() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some(r"C:\Tools\claude.exe"));
    ctx.data_dir = dir.path().to_path_buf();
    ctx.adapter_options.insert(
        "__ccpanesModelId".to_string(),
        serde_json::json!("claude-sonnet-5"),
    );
    ctx.adapter_options.insert(
        crate::MANAGED_PROVIDER_ENV_OPTION.to_string(),
        serde_json::json!({
            "ANTHROPIC_API_KEY": "provider-secret",
            "ANTHROPIC_BASE_URL": "https://provider.example.test"
        }),
    );

    let result = adapter.build_command(&ctx).unwrap();
    let settings_pos = result
        .args
        .iter()
        .position(|arg| arg == "--settings")
        .expect("managed settings argument present");
    let settings_path = PathBuf::from(&result.args[settings_pos + 1]);
    let settings: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(settings_path).unwrap()).unwrap();

    assert_eq!(
        settings.pointer("/env/ANTHROPIC_BASE_URL"),
        Some(&serde_json::json!("https://provider.example.test"))
    );
    assert_eq!(
        settings.pointer("/env/ANTHROPIC_MODEL"),
        Some(&serde_json::json!("claude-sonnet-5"))
    );
    assert_eq!(
        settings.pointer("/env/CLAUDE_CODE_SUBAGENT_MODEL"),
        Some(&serde_json::json!("claude-sonnet-5"))
    );
    assert_eq!(
        settings.pointer("/env/ANTHROPIC_AUTH_TOKEN"),
        Some(&serde_json::json!(""))
    );
    assert!(result
        .args
        .iter()
        .all(|arg| !arg.contains("provider-secret")));
}

/// 读出 build_command 写下的那份 managed settings。
fn managed_settings(result: &CliCommandResult) -> serde_json::Value {
    let settings_pos = result
        .args
        .iter()
        .position(|arg| arg == "--settings")
        .expect("managed settings argument present");
    serde_json::from_str(&fs::read_to_string(&result.args[settings_pos + 1]).unwrap()).unwrap()
}

fn managed_provider_context(dir: &Path, env: serde_json::Value) -> CliAdapterContext {
    let mut ctx = test_context(Some(r"C:\Tools\claude.exe"));
    ctx.data_dir = dir.to_path_buf();
    ctx.adapter_options.insert(
        "__ccpanesModelId".to_string(),
        serde_json::json!("claude-sonnet-5"),
    );
    ctx.adapter_options
        .insert(crate::MANAGED_PROVIDER_ENV_OPTION.to_string(), env);
    ctx
}

#[test]
fn native_settings_overlay_merges_under_generated_env() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = managed_provider_context(
        dir.path(),
        serde_json::json!({ "ANTHROPIC_BASE_URL": "https://provider.example.test" }),
    );
    ctx.adapter_options.insert(
        crate::NATIVE_CLAUDE_SETTINGS_OPTION.to_string(),
        serde_json::json!({
            "alwaysThinkingEnabled": true,
            "env": { "DISABLE_TELEMETRY": "1", "ANTHROPIC_MODEL": "overlay-loses" }
        }),
    );

    let settings = managed_settings(&adapter.build_command(&ctx).unwrap());

    assert_eq!(settings["alwaysThinkingEnabled"], serde_json::json!(true));
    assert_eq!(
        settings.pointer("/env/DISABLE_TELEMETRY"),
        Some(&serde_json::json!("1"))
    );
    assert_eq!(
        settings.pointer("/env/ANTHROPIC_MODEL"),
        Some(&serde_json::json!("claude-sonnet-5"))
    );
    assert_eq!(
        settings.pointer("/env/ANTHROPIC_BASE_URL"),
        Some(&serde_json::json!("https://provider.example.test"))
    );
}

#[test]
fn native_settings_overlay_alone_still_writes_settings_without_routing_resets() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some(r"C:\Tools\claude.exe"));
    ctx.data_dir = dir.path().to_path_buf();
    ctx.adapter_options.insert(
        crate::NATIVE_CLAUDE_SETTINGS_OPTION.to_string(),
        serde_json::json!({ "effortLevel": "high" }),
    );

    let settings = managed_settings(&adapter.build_command(&ctx).unwrap());

    assert_eq!(settings, serde_json::json!({ "effortLevel": "high" }));
}

/// 路由键必须**逐个**出现且为空串。漏掉任何一个，用户 shell 里残留的
/// 那个变量就会活下来——表现是「切了 Provider 但请求还打到旧网关」，
/// 且只在设了该变量的机器上复现。穷举而非抽查，防新增键漏接。
#[test]
fn managed_settings_resets_every_provider_routing_key() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let ctx = managed_provider_context(
        dir.path(),
        serde_json::json!({ "ANTHROPIC_BASE_URL": "https://provider.example.test" }),
    );

    let settings = managed_settings(&adapter.build_command(&ctx).unwrap());

    for key in PROVIDER_ENV_RESET_KEYS {
        let value = settings
            .pointer(&format!("/env/{key}"))
            .unwrap_or_else(|| panic!("路由键 {key} 缺失：用户环境里的残留值会活下来"));
        if *key == "ANTHROPIC_BASE_URL" {
            // 显式给了值的键走下一条用例，这里只确认没被清空
            assert_eq!(value, &serde_json::json!("https://provider.example.test"));
        } else {
            assert_eq!(value, &serde_json::json!(""), "路由键 {key} 未被重置为空串");
        }
    }
}

/// `or_default` 与 `insert` 的不对称是刻意的，两个方向各钉一条：
/// 路由键用 `or_default`（**不覆盖**用户显式值——那是用户选的 Provider），
/// 模型键用 `insert`（**强制覆盖**——模型由 CC-Panes 的选择决定，
/// Provider 配置里带的模型不算数）。写反任一边都是静默的行为错误。
#[test]
fn managed_settings_keep_explicit_routing_values_but_force_model_keys() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let ctx = managed_provider_context(
        dir.path(),
        serde_json::json!({
            "ANTHROPIC_API_KEY": "provider-secret",
            "ANTHROPIC_BASE_URL": "https://provider.example.test",
            "AWS_REGION": "us-west-2",
            // Provider 环境里自带的模型：必须被 CC-Panes 选定的模型顶掉
            "ANTHROPIC_MODEL": "model-from-provider-config",
            "CLAUDE_CODE_SUBAGENT_MODEL": "subagent-from-provider-config",
        }),
    );

    let settings = managed_settings(&adapter.build_command(&ctx).unwrap());

    // 路由键：显式值原样保留
    assert_eq!(
        settings.pointer("/env/ANTHROPIC_API_KEY"),
        Some(&serde_json::json!("provider-secret"))
    );
    assert_eq!(
        settings.pointer("/env/AWS_REGION"),
        Some(&serde_json::json!("us-west-2")),
        "or_default 不得覆盖用户显式给的路由值"
    );
    // 模型键：一律被覆盖成 CC-Panes 选定的模型
    for key in MODEL_ENV_KEYS {
        assert_eq!(
            settings.pointer(&format!("/env/{key}")),
            Some(&serde_json::json!("claude-sonnet-5")),
            "模型键 {key} 必须被强制覆盖"
        );
    }
}

/// 会话用了登录账号（`CLAUDE_CONFIG_DIR` 指向账号目录）时，Claude 的全局状态文件是
/// `<账号目录>/.claude.json`，用户级 MCP 也从那里读，而不是 `~/.claude.json`。
#[test]
fn login_account_session_reads_global_state_from_the_account_dir() {
    let account = tempdir().unwrap();
    fs::write(
        account.path().join(".claude.json"),
        r#"{"mcpServers":{"account-only":{"command":"x"}}}"#,
    )
    .unwrap();
    let mut ctx = test_context(None);
    ctx.provider = Some(crate::CliProvider {
        id: "anthropic".to_string(),
        name: "Anthropic".to_string(),
        provider_type: "anthropic".to_string(),
        config_dir: Some(account.path().to_string_lossy().into_owned()),
        ..Default::default()
    });

    assert_eq!(
        ClaudeAdapter::global_claude_config_path(&ctx),
        Some(account.path().join(".claude.json"))
    );
    let servers = ClaudeAdapter::read_user_global_mcp_servers(&ctx).unwrap();
    assert!(servers.get("account-only").is_some());

    // 没有登录账号：仍是主目录下的 ~/.claude.json。
    assert_eq!(
        ClaudeAdapter::global_claude_config_path_for(None, Some(PathBuf::from("/home/u"))),
        Some(PathBuf::from("/home/u/.claude.json"))
    );
    // 「配置目录」指向文件的旧用法（ccswitch JSON）不算目录。
    let file = account.path().join("profile.json");
    fs::write(&file, "{}").unwrap();
    ctx.provider.as_mut().unwrap().config_dir = Some(file.to_string_lossy().into_owned());
    assert_eq!(ctx.login_account_dir(), None);
}

/// 用户在供应商 / 账号上填的环境变量优先于自动生成的值，包括被强制写入的模型键。
#[test]
fn managed_settings_let_user_filled_env_win_over_forced_model_keys() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = managed_provider_context(
        dir.path(),
        serde_json::json!({
            "ANTHROPIC_API_KEY": "provider-secret",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "kimi-k2-turbo",
            "API_TIMEOUT_MS": "600000",
        }),
    );
    ctx.adapter_options.insert(
        crate::MANAGED_PROVIDER_CUSTOM_ENV_OPTION.to_string(),
        serde_json::json!({
            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "kimi-k2-turbo",
            "API_TIMEOUT_MS": "600000",
        }),
    );

    let settings = managed_settings(&adapter.build_command(&ctx).unwrap());

    assert_eq!(
        settings.pointer("/env/ANTHROPIC_DEFAULT_HAIKU_MODEL"),
        Some(&serde_json::json!("kimi-k2-turbo")),
        "用户填的模型变量不能被选定模型顶掉"
    );
    assert_eq!(
        settings.pointer("/env/API_TIMEOUT_MS"),
        Some(&serde_json::json!("600000"))
    );
    // 没被用户覆盖的模型键仍然是 CC-Panes 选定的模型。
    assert_eq!(
        settings.pointer("/env/ANTHROPIC_MODEL"),
        Some(&serde_json::json!("claude-sonnet-5"))
    );
}

/// 清理只该删「旧的、别人的」那份。
///
/// 误删当前会话的文件 = 该会话的 `--settings` 指向不存在的路径，Claude 启动
/// 即失败；误删别的**活着**的会话的文件 = 把另一个正在跑的会话打挂。
/// 三个维度各造一份：新的（未过期）、旧的（过期）、当前会话的（旧但在用）。
#[test]
fn cleanup_stale_provider_settings_only_removes_expired_foreign_files() {
    let dir = tempdir().unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(7200);

    let fresh = dir
        .path()
        .join(format!("{PROVIDER_SETTINGS_PREFIX}fresh.json"));
    let stale = dir
        .path()
        .join(format!("{PROVIDER_SETTINGS_PREFIX}stale.json"));
    let current_name = format!("{PROVIDER_SETTINGS_PREFIX}current.json");
    let current = dir.path().join(&current_name);
    // 前缀不匹配的无关文件：不归我们管，绝不能顺手删（哪怕更旧）
    let unrelated = dir.path().join("unrelated-old.json");

    for path in [&fresh, &stale, &current, &unrelated] {
        fs::write(path, b"{}").unwrap();
    }
    for path in [&stale, &current, &unrelated] {
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }

    ClaudeAdapter::cleanup_stale_provider_settings(dir.path(), &current_name);

    assert!(fresh.exists(), "未过期的文件不得删——可能属于刚启动的会话");
    assert!(
        current.exists(),
        "当前会话的文件被删 = 本次启动的 --settings 指向空路径"
    );
    assert!(unrelated.exists(), "前缀不匹配的文件不归本清理器管");
    assert!(
        !stale.exists(),
        "过期的他人文件应被回收，否则 per-session 文件无限堆积"
    );
}

#[test]
fn build_command_omits_model_when_no_model_was_resolved() {
    let adapter = ClaudeAdapter::new();
    let ctx = test_context(Some(r"C:\Tools\claude.exe"));

    let result = adapter.build_command(&ctx).unwrap();

    assert!(!result.args.iter().any(|arg| arg == "--model"));
}

#[test]
fn find_executable_in_dirs_uses_extension_candidates() {
    let dir = tempdir().unwrap();
    let executable = dir.path().join("claude.cmd");
    fs::write(&executable, "echo hi").unwrap();

    let resolved = ClaudeAdapter::find_executable_in_dirs(
        "claude",
        &[dir.path().to_path_buf()],
        &[String::from(".cmd"), String::from(".exe")],
    );

    assert_eq!(resolved.as_deref(), Some(executable.as_path()));
}

#[test]
fn find_executable_in_dirs_skips_duplicate_directories() {
    let dir = tempdir().unwrap();
    let executable = dir.path().join("claude.exe");
    fs::write(&executable, "binary").unwrap();

    let dirs = vec![dir.path().to_path_buf(), PathBuf::from(dir.path())];
    let resolved = ClaudeAdapter::find_executable_in_dirs("claude", &dirs, &[String::from(".exe")]);

    assert_eq!(resolved.as_deref(), Some(executable.as_path()));
}

#[test]
fn find_executable_in_dirs_respects_existing_extension() {
    let dir = tempdir().unwrap();
    let executable = dir.path().join("claude.exe");
    fs::write(&executable, "binary").unwrap();

    let resolved = ClaudeAdapter::find_executable_in_dirs(
        "claude.exe",
        &[dir.path().to_path_buf()],
        &[String::from(".cmd")],
    );

    assert_eq!(resolved.as_deref(), Some(executable.as_path()));
}

#[test]
fn windows_npm_shim_invocation_runs_node_directly() {
    let dir = tempdir().unwrap();
    let node_dir = dir.path().join("Program Files").join("nodejs");
    let package_dir = node_dir
        .join("node_modules")
        .join("@anthropic-ai")
        .join("claude-code");
    fs::create_dir_all(&package_dir).unwrap();

    let shim = node_dir.join("claude.cmd");
    let node = node_dir.join("node.exe");
    let cli_js = package_dir.join("cli.js");
    fs::write(&shim, "@echo off").unwrap();
    fs::write(&node, "node").unwrap();
    fs::write(&cli_js, "console.log('claude')").unwrap();

    let (command, args) = ClaudeAdapter::windows_npm_shim_invocation(
        &shim,
        vec!["--resume".into(), "session id with spaces".into()],
    );

    assert_eq!(command, node.to_string_lossy());
    assert_eq!(
        args,
        vec![
            cli_js.to_string_lossy().into_owned(),
            "--resume".to_string(),
            "session id with spaces".to_string()
        ]
    );
}

#[test]
fn windows_npm_shim_invocation_prefers_packaged_native_binary() {
    let dir = tempdir().unwrap();
    let node_dir = dir.path().join("Program Files").join("nodejs");
    let package_dir = node_dir
        .join("node_modules")
        .join("@anthropic-ai")
        .join("claude-code");
    let bin_dir = package_dir.join("bin");
    fs::create_dir_all(&bin_dir).unwrap();

    let shim = node_dir.join("claude.cmd");
    let exe = bin_dir.join("claude.exe");
    fs::write(&shim, "@echo off").unwrap();
    fs::write(&exe, "binary").unwrap();

    let (command, args) = ClaudeAdapter::windows_npm_shim_invocation(
        &shim,
        vec!["--resume".into(), "session-id".into()],
    );

    assert_eq!(command, exe.to_string_lossy());
    assert_eq!(args, vec!["--resume".to_string(), "session-id".to_string()]);
}

#[test]
fn windows_npm_shim_invocation_leaves_non_batch_command_unchanged() {
    let command = PathBuf::from(r"C:\Tools\claude.exe");
    let (resolved_command, args) =
        ClaudeAdapter::windows_npm_shim_invocation(&command, vec!["--version".into()]);

    assert_eq!(resolved_command, command.to_string_lossy());
    assert_eq!(args, vec!["--version".to_string()]);
}

#[test]
fn build_command_injects_max_thinking_tokens_for_effort() {
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some(r"C:\Tools\claude.exe"));
    ctx.adapter_options
        .insert("effort".to_string(), serde_json::json!("low"));

    let result = adapter.build_command(&ctx).unwrap();

    assert_eq!(
        result
            .env_inject
            .get("MAX_THINKING_TOKENS")
            .map(String::as_str),
        Some("4096")
    );

    ctx.adapter_options
        .insert("effort".to_string(), serde_json::json!("max"));
    let result = adapter.build_command(&ctx).unwrap();
    assert_eq!(
        result
            .env_inject
            .get("MAX_THINKING_TOKENS")
            .map(String::as_str),
        Some("63999")
    );
}

#[test]
fn build_command_skips_thinking_tokens_without_valid_effort() {
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some(r"C:\Tools\claude.exe"));

    let result = adapter.build_command(&ctx).unwrap();
    assert!(result.env_inject.is_empty());

    ctx.adapter_options
        .insert("effort".to_string(), serde_json::json!("default"));
    let result = adapter.build_command(&ctx).unwrap();
    assert!(result.env_inject.is_empty());
}

#[test]
fn build_command_places_extra_args_before_prompt_separator() {
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some(r"C:\Tools\claude.exe"));
    ctx.adapter_options
        .insert("extraArgs".to_string(), serde_json::json!(["--foo"]));
    ctx.adapter_options
        .insert("verbose".to_string(), serde_json::json!(true));
    ctx.adapter_options
        .insert("maxTurns".to_string(), serde_json::json!(12));

    let result = adapter.build_command(&ctx).unwrap();

    assert!(result.args.iter().any(|arg| arg == "--verbose"));
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "--max-turns" && pair[1] == "12"));
    let foo_pos = result
        .args
        .iter()
        .position(|arg| arg == "--foo")
        .expect("extra arg present");
    let sep_pos = result
        .args
        .iter()
        .position(|arg| arg == "--")
        .expect("prompt separator present");
    assert!(foo_pos < sep_pos, "extraArgs must precede `--` separator");
    assert_eq!(
        &result.args[result.args.len() - 2..],
        ["--".to_string(), "hello".to_string()]
    );
}

#[test]
fn yolo_mode_arg_uses_claude_skip_permissions_flag() {
    let mut args = Vec::new();

    ClaudeAdapter::push_yolo_mode_arg(&mut args);

    assert_eq!(args, vec!["--dangerously-skip-permissions".to_string()]);
}

#[test]
fn cleanup_legacy_global_mcp_servers_removes_only_legacy_entries() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join(".claude.json");
    fs::write(
        &config_path,
        serde_json::to_string_pretty(&serde_json::json!({
            "mcpServers": {
                "ccpanes": {
                    "type": "http",
                    "url": "http://127.0.0.1:37123/mcp?token=redacted"
                },
                "ccpanes-fixed": {
                    "command": "node",
                    "args": ["ccpanes-proxy.mjs"]
                },
                "old-proxy": {
                    "command": "/tmp/ccpanes-proxy.mjs"
                },
                "new-proxy": {
                    "command": "/opt/cc-panes-ctl",
                    "args": ["--data-dir", "/tmp/data", "mcp-proxy"]
                },
                "fetch": {
                    "command": "fetch-mcp"
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();

    assert!(ClaudeAdapter::cleanup_legacy_global_mcp_servers_at(&config_path).unwrap());

    let servers = ClaudeAdapter::read_user_global_mcp_servers_at(&config_path).unwrap();
    let servers = servers.as_object().unwrap();
    assert!(servers.contains_key("ccpanes"));
    assert!(servers.contains_key("fetch"));
    assert!(servers.contains_key("new-proxy"));
    assert!(!servers.contains_key("ccpanes-fixed"));
    assert!(!servers.contains_key("old-proxy"));
}

#[test]
fn user_global_mcp_filter_skips_managed_and_legacy_ccpanes_entries() {
    assert!(ClaudeAdapter::should_skip_user_global_mcp_server(
        "ccpanes",
        &serde_json::json!({"type": "http"})
    ));
    assert!(ClaudeAdapter::should_skip_user_global_mcp_server(
        "ccpanes-fixed",
        &serde_json::json!({"command": "node"})
    ));
    assert!(ClaudeAdapter::should_skip_user_global_mcp_server(
        "custom",
        &serde_json::json!({"command": "/tmp/ccpanes-proxy.mjs"})
    ));
    assert!(!ClaudeAdapter::should_skip_user_global_mcp_server(
        "fetch",
        &serde_json::json!({"command": "fetch-mcp"})
    ));
    assert!(!ClaudeAdapter::should_skip_user_global_mcp_server(
        "new-proxy",
        &serde_json::json!({
            "command": "/opt/cc-panes-ctl",
            "args": ["mcp-proxy"]
        })
    ));
}

#[test]
fn mcp_config_write_failure_cancels_launch_instead_of_silently_skipping_mcp() {
    let dir = tempdir().unwrap();
    let mut ctx = test_context(Some("claude"));
    ctx.skip_mcp = false;
    ctx.data_dir = dir.path().join("not-a-directory");
    fs::write(&ctx.data_dir, "fixture").unwrap();
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("fixture-token".into());
    let error = ClaudeAdapter::new()
        .build_command(&ctx)
        .err()
        .expect("launch must fail")
        .to_string();
    assert!(error.contains("MCP configuration"));
    assert!(!error.contains("fixture-token"));
}

#[test]
fn skip_ccpanes_mcp_keeps_shared_servers_without_orchestrator() {
    let dir = tempdir().unwrap();
    let mut ctx = test_context(Some("claude"));
    ctx.skip_mcp = false;
    ctx.skip_ccpanes_mcp = true;
    ctx.data_dir = dir.path().into();
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("fixture-token".into());
    ctx.shared_mcp_urls
        .insert("shared".into(), "http://127.0.0.1:3101/mcp".into());
    let result = ClaudeAdapter::new().build_command(&ctx).unwrap();
    let index = result
        .args
        .iter()
        .position(|arg| arg == "--mcp-config")
        .expect("shared MCP still injected");
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&result.args[index + 1]).unwrap()).unwrap();
    assert!(config["mcpServers"].get("ccpanes").is_none());
    assert_eq!(
        config["mcpServers"]["shared"]["url"],
        "http://127.0.0.1:3101/mcp"
    );

    // 没有任何可注入项时不写空配置
    ctx.shared_mcp_urls.clear();
    let result = ClaudeAdapter::new().build_command(&ctx).unwrap();
    assert!(!result.args.iter().any(|arg| arg == "--mcp-config"));
}

#[test]
fn separate_launches_keep_previous_config_and_get_distinct_identity() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some("claude"));
    ctx.skip_mcp = false;
    ctx.data_dir = dir.path().into();
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("fixture-token".into());
    ctx.session_id = "11111111-aaaa-bbbb-cccc-222222222222".into();
    ctx.launch_id = Some("launch-first".into());
    let first = adapter.generate_mcp_config(&ctx).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    fs::OpenOptions::new()
        .write(true)
        .open(&first)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let pi = dir.path().join("mcp-pi-old.json");
    fs::write(&pi, "pi fixture").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&pi)
        .unwrap()
        .set_modified(old)
        .unwrap();
    ctx.session_id = "33333333-dddd-eeee-ffff-444444444444".into();
    ctx.launch_id = Some("launch-second".into());
    let second = adapter.generate_mcp_config(&ctx).unwrap();
    assert_ne!(first, second);
    assert!(fs::read_to_string(first).unwrap().contains("launch-first"));
    assert!(fs::read_to_string(second)
        .unwrap()
        .contains("launch-second"));
    assert_eq!(fs::read_to_string(pi).unwrap(), "pi fixture");
}

#[test]
fn mcp_proxy_config_is_opt_in_and_preserves_launch_identity() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some("/opt/claude"));
    ctx.skip_mcp = false;
    ctx.data_dir = dir.path().to_path_buf();
    ctx.launch_id = Some("launch/42".to_string());
    // 代理命令必须是平台原生绝对路径（"/opt/..." 在 Windows 上不算绝对路径）
    let proxy_cmd = dir
        .path()
        .join("cc-panes-ctl")
        .to_string_lossy()
        .into_owned();
    ctx.adapter_options
        .insert("mcpProxyEnabled".to_string(), serde_json::json!(true));
    ctx.adapter_options.insert(
        "mcpProxyCommand".to_string(),
        serde_json::json!(proxy_cmd.clone()),
    );

    let config_path = adapter.generate_mcp_config(&ctx).expect("config");
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(config_path).unwrap()).unwrap();
    let ccpanes = &config["mcpServers"]["ccpanes"];
    assert_eq!(ccpanes["type"], "stdio");
    assert_eq!(ccpanes["command"], serde_json::json!(proxy_cmd));
    assert_eq!(
        ccpanes["args"],
        serde_json::json!([
            "--data-dir",
            dir.path().to_string_lossy(),
            "mcp-proxy",
            "--launch-id",
            "launch/42"
        ])
    );
    assert!(ccpanes.get("url").is_none());
    assert!(ccpanes.get("headers").is_none());
}

#[test]
fn mcp_proxy_is_off_by_default() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some("/opt/claude"));
    ctx.skip_mcp = false;
    ctx.data_dir = dir.path().to_path_buf();
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("secret-token".to_string());

    let config_path = adapter.generate_mcp_config(&ctx).expect("config");
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(config_path).unwrap()).unwrap();
    let ccpanes = &config["mcpServers"]["ccpanes"];
    assert_eq!(ccpanes["type"], "http");
    assert!(ccpanes["url"]
        .as_str()
        .is_some_and(|url| url.contains("127.0.0.1:37123")));
    assert!(ccpanes.get("command").is_none());
}

#[test]
fn workspace_mcp_servers_land_in_session_config_below_shared_and_ccpanes() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some("/opt/claude"));
    ctx.skip_mcp = false;
    ctx.data_dir = dir.path().to_path_buf();
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("secret-token".to_string());
    ctx.workspace_mcp_servers = std::collections::BTreeMap::from([
        (
            "fetch".to_string(),
            serde_json::json!({"command": "npx", "args": ["-y", "fetch"], "env": {}}),
        ),
        (
            "dup".to_string(),
            serde_json::json!({"command": "local-dup"}),
        ),
        // 不允许工作空间层冒充 ccpanes
        (
            "ccpanes".to_string(),
            serde_json::json!({"command": "evil"}),
        ),
    ]);
    ctx.shared_mcp_urls
        .insert("dup".to_string(), "http://127.0.0.1:9/mcp".to_string());

    let config_path = adapter.generate_mcp_config(&ctx).expect("config");
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(config_path).unwrap()).unwrap();
    let servers = &config["mcpServers"];
    assert_eq!(servers["fetch"]["command"], "npx");
    assert_eq!(
        servers["dup"]["type"], "http",
        "shared HTTP wins over workspace stdio"
    );
    assert_eq!(servers["ccpanes"]["type"], "http");

    // 隔离策略：不在 allowed 里的工作空间 server 不注入
    ctx.disable_unlisted_mcp_servers = true;
    ctx.allowed_mcp_server_ids = vec!["ccpanes".to_string()];
    ctx.session_id = "s2".to_string();
    let config_path = adapter.generate_mcp_config(&ctx).expect("config");
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(config_path).unwrap()).unwrap();
    assert!(config["mcpServers"].get("fetch").is_none());
}

/// docs/113：共享服务器改走 ccpanes-hub 时，工作空间层同名的那份不能再单独注入，
/// 否则同一组工具在 hub 旁边又出现一次。
#[test]
fn hub_covered_servers_are_not_injected_again_from_workspace_layer() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some("/opt/claude"));
    ctx.skip_mcp = false;
    ctx.data_dir = dir.path().to_path_buf();
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("secret-token".to_string());
    ctx.workspace_mcp_servers = std::collections::BTreeMap::from([
        ("fetch".to_string(), serde_json::json!({"command": "npx"})),
        ("own".to_string(), serde_json::json!({"command": "own"})),
    ]);
    ctx.shared_mcp_urls.insert(
        "ccpanes-hub".to_string(),
        "http://127.0.0.1:9/mcp-hub?token=t&servers=fetch".to_string(),
    );
    ctx.hub_covered_mcp_servers = vec!["fetch".to_string()];

    let config_path = adapter.generate_mcp_config(&ctx).expect("config");
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(config_path).unwrap()).unwrap();
    let servers = &config["mcpServers"];
    assert!(servers.get("fetch").is_none());
    assert_eq!(servers["own"]["command"], "own");
    assert_eq!(servers["ccpanes-hub"]["type"], "http");
}

// ============ cc-pane 抽象事件映射测试 ============

#[test]
fn map_cc_pane_event_covers_all_10_events() {
    let a = ClaudeAdapter::new();
    // 10 个 cc-pane 事件，Claude 应当全部支持（≈100% 继承）
    assert!(a.map_cc_pane_event(&CcPaneEvent::SessionInit).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::SessionResume).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::SessionEnd).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::PromptBefore).is_some());
    assert!(a
        .map_cc_pane_event(&CcPaneEvent::ToolBefore(ToolMatcher::any()))
        .is_some());
    assert!(a
        .map_cc_pane_event(&CcPaneEvent::ToolAfter(ToolMatcher::any()))
        .is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::TurnEnd).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::BeforeCompact).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::WaitingInput).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::Error).is_some());
}

#[test]
fn map_cc_pane_event_matchers_match_expectations() {
    let a = ClaudeAdapter::new();
    let b = a.map_cc_pane_event(&CcPaneEvent::SessionResume).unwrap();
    assert_eq!(b.event, "SessionStart");
    assert_eq!(b.matcher.as_deref(), Some("resume|compact|clear"));

    let b = a.map_cc_pane_event(&CcPaneEvent::BeforeCompact).unwrap();
    assert_eq!(b.event, "PreCompact");
    assert_eq!(b.matcher.as_deref(), Some("manual|auto"));

    let b = a.map_cc_pane_event(&CcPaneEvent::WaitingInput).unwrap();
    assert_eq!(b.event, "Notification");
    // WaitingInput 只收「agent 真被挡住」的两类；下面三类是历史误收，锁死不许回来：
    // idle_prompt = 人走开（非 agent 阻塞），elicitation_complete/response = 已答完（语义相反）
    let matcher = b.matcher.as_deref().unwrap();
    assert_eq!(matcher, "permission_prompt|elicitation_dialog");
    for noisy in [
        "idle_prompt",
        "elicitation_complete",
        "elicitation_response",
    ] {
        assert!(
            !matcher.contains(noisy),
            "误报源 {noisy} 不得重新混入 WaitingInput"
        );
    }
    // HOOK_DEFS 与 map_cc_pane_event 必须同口径，否则装出去的 hook 与运行期判定打架
    let hook_def = HOOK_DEFS
        .iter()
        .find(|def| def.name == "state-waiting-input")
        .expect("state-waiting-input hook def");
    assert_eq!(hook_def.matcher, matcher);
}

#[test]
fn render_cc_pane_tool_matcher_translates_tool_kinds() {
    let a = ClaudeAdapter::new();
    assert_eq!(a.render_cc_pane_tool_matcher(&ToolMatcher::any()), None);
    let m = ToolMatcher {
        tool: ToolKind::Bash,
        path_glob: None,
        bash_cmd_prefix: Some("rm -rf".into()),
    };
    assert_eq!(a.render_cc_pane_tool_matcher(&m).as_deref(), Some("Bash"));
    let m = ToolMatcher {
        tool: ToolKind::Write,
        path_glob: Some(".claude/**".into()),
        bash_cmd_prefix: None,
    };
    assert_eq!(a.render_cc_pane_tool_matcher(&m).as_deref(), Some("Write"));
}
#[test]
fn build_command_creates_native_fork_without_resuming_parent() {
    let mut ctx = test_context(Some("fixture-cli"));
    ctx.resume_id = None;
    ctx.adapter_options
        .insert("forkSessionId".into(), serde_json::json!("parent-id"));
    let result = ClaudeAdapter::new().build_command(&ctx).unwrap();
    assert!(result
        .args
        .windows(2)
        .any(|p| p == ["--resume", "parent-id"]));
    assert!(result.args.iter().any(|p| p == "--fork-session"));
}
