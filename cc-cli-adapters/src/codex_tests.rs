use super::*;
use tempfile::tempdir;

#[cfg(windows)]
#[test]
fn wsl_migration_attempt_guard_is_once_per_distro() {
    // 用测试独有的 distro 名，避免与同进程其他测试互相污染进程级静态
    let d1 = format!("test-distro-{}", std::process::id());
    let d2 = format!("{d1}-other");

    assert!(!CodexAdapter::wsl_migration_already_attempted(&d1));
    assert!(CodexAdapter::wsl_migration_already_attempted(&d1));
    // 不同 distro 互不影响
    assert!(!CodexAdapter::wsl_migration_already_attempted(&d2));
    assert!(CodexAdapter::wsl_migration_already_attempted(&d2));
}

fn test_context(executable_override: Option<&str>) -> CliAdapterContext {
    CliAdapterContext {
        session_id: "test-session".to_string(),
        project_path: "/tmp/project".to_string(),
        workspace_path: None,
        provider: None,
        executable_override: executable_override.map(str::to_string),
        adapter_options: Default::default(),
        resume_id: Some("thread-123".to_string()),
        issued_session_id: None,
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

#[cfg(not(windows))]
#[test]
fn sync_project_hooks_writes_codex_config_and_reports_degraded_status() {
    let dir = tempdir().unwrap();
    let project_path = dir.path();
    let hook_binary = project_path.join("cc-panes-cli-hook");
    fs::write(&hook_binary, b"hook").unwrap();

    let adapter = CodexAdapter::new();
    let desired = HashMap::from([("session-inject".to_string(), true)]);

    adapter
        .sync_project_hooks(project_path, Some(&hook_binary), &desired)
        .unwrap();

    let config = fs::read_to_string(project_path.join(".codex").join("config.toml")).unwrap();
    let hooks = fs::read_to_string(project_path.join(".codex").join("hooks.json")).unwrap();
    assert!(hooks.contains("if [ -x"));

    // codex_hooks 是否写入取决于 host codex 版本（版本门控）；integration 测试只断言
    // 版本无关的 hooks=true，版本门控行为由 apply_hooks_feature_keys 单测覆盖。
    assert!(config.contains("hooks = true"));
    assert!(hooks.contains("SessionStart"));
    assert!(hooks.contains("session-init"));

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
    assert!(session.supported);
    // 0.12.22：PostToolUse 已翻开（台账记录 Bash 命令），hooks.json 里必须出现。
    assert!(plan.supported);
    assert!(plan.enabled);
    assert!(plan.reason.is_none());
    assert!(hooks.contains("PostToolUse"));
    assert!(hooks.contains("tool-after"));
    assert!(!hooks.contains("Loading CC-Panes context"));
}

#[test]
fn skip_ccpanes_mcp_disables_ccpanes_but_keeps_shared_overrides() {
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    ctx.skip_mcp = false;
    ctx.skip_ccpanes_mcp = true;
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("fixture-token".into());
    ctx.shared_mcp_urls
        .insert("shared".into(), "http://127.0.0.1:3101/mcp".into());
    let args = CodexAdapter::new().build_command(&ctx).unwrap().args;
    assert!(args
        .iter()
        .any(|arg| arg == "mcp_servers.ccpanes.enabled=false"));
    assert!(!args.iter().any(|arg| arg.contains("fixture-token")));
    assert!(args
        .iter()
        .any(|arg| arg.starts_with("mcp_servers.shared.url=")));
}

#[test]
fn build_command_uses_executable_override() {
    let adapter = CodexAdapter::new();
    let ctx = test_context(Some("/opt/codex-next/bin/codex"));

    let result = adapter.build_command(&ctx).unwrap();

    assert_eq!(result.command, "/opt/codex-next/bin/codex");
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "resume" && pair[1] == "thread-123"));
    assert_eq!(result.args.last().map(String::as_str), Some("hello"));
}

#[test]
fn build_command_injects_model_before_resume_subcommand() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    ctx.adapter_options
        .insert("__ccpanesModelId".to_string(), serde_json::json!("gpt-5.4"));

    let result = adapter.build_command(&ctx).unwrap();

    let model_pos = result
        .args
        .windows(2)
        .position(|pair| pair[0] == "--model" && pair[1] == "gpt-5.4")
        .expect("model argument present");
    let resume_pos = result
        .args
        .iter()
        .position(|arg| arg == "resume")
        .expect("resume subcommand present");
    assert!(model_pos < resume_pos);
}

#[test]
fn build_command_injects_native_config_leaves_before_resume_subcommand() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    ctx.adapter_options.insert(
        crate::NATIVE_CODEX_CONFIG_OPTION.to_string(),
        serde_json::json!([
            "service_tier=\"fast\"",
            "model_context_window=400000",
            "not-a-pair"
        ]),
    );

    let result = adapter.build_command(&ctx).unwrap();

    let tier_pos = result
        .args
        .windows(2)
        .position(|pair| pair[0] == "-c" && pair[1] == "service_tier=\"fast\"")
        .expect("native config leaf present");
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "-c" && pair[1] == "model_context_window=400000"));
    assert!(!result.args.iter().any(|arg| arg == "not-a-pair"));
    let resume_pos = result
        .args
        .iter()
        .position(|arg| arg == "resume")
        .expect("resume subcommand present");
    assert!(tier_pos < resume_pos);
}

#[test]
fn build_command_selects_explicit_open_ai_provider() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("codex-test"));
    ctx.provider = Some(crate::CliProvider {
        id: "provider/ai".to_string(),
        name: "ai".to_string(),
        provider_type: "open_ai".to_string(),
        api_key: Some("secret-provider-key".to_string()),
        base_url: Some("https://provider.example/v1".to_string()),
        ..Default::default()
    });

    let result = adapter.build_command(&ctx).unwrap();

    assert!(result
        .args
        .iter()
        .any(|arg| { arg == "model_provider=\"ccpanes_provider_ai\"" }));
    assert!(result.args.iter().any(|arg| {
        arg == "model_providers.ccpanes_provider_ai.base_url=\"https://provider.example/v1\""
    }));
    assert!(result.args.iter().any(|arg| {
        arg == "model_providers.ccpanes_provider_ai.env_key=\"CCPANES_CODEX_API_KEY\""
    }));
    assert!(result
        .args
        .iter()
        .any(|arg| { arg == "model_providers.ccpanes_provider_ai.wire_api=\"responses\"" }));
    assert_eq!(
        result
            .env_inject
            .get("CCPANES_CODEX_API_KEY")
            .map(String::as_str),
        Some("secret-provider-key")
    );
    assert!(!result
        .args
        .iter()
        .any(|arg| arg.contains("secret-provider-key")));
}

#[test]
fn build_command_turns_off_analytics_only_when_asked() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("codex-test"));
    let provider = crate::CliProvider {
        id: "relay".to_string(),
        name: "relay".to_string(),
        provider_type: "local_gateway".to_string(),
        api_key: Some("k".to_string()),
        disable_telemetry: true,
        ..Default::default()
    };
    ctx.provider = Some(provider.clone());
    let on = adapter.build_command(&ctx).unwrap();
    let pos = on
        .args
        .iter()
        .position(|arg| arg == CODEX_ANALYTICS_OFF)
        .expect("analytics override present (any provider type)");
    assert_eq!(on.args[pos - 1], "-c");

    ctx.provider = Some(crate::CliProvider {
        disable_telemetry: false,
        ..provider
    });
    let off = adapter.build_command(&ctx).unwrap();
    assert!(!off.args.iter().any(|arg| arg.starts_with("analytics.")));
    ctx.provider = None;
    let none = adapter.build_command(&ctx).unwrap();
    assert!(!none.args.iter().any(|arg| arg.starts_with("analytics.")));
}

#[test]
fn build_command_leaves_login_account_without_key_or_endpoint_to_codex_own_login() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("codex-test"));
    ctx.provider = Some(crate::CliProvider {
        id: "provider/ai".to_string(),
        name: "ai".to_string(),
        provider_type: "open_ai".to_string(),
        config_dir: Some("/accounts/codex-work".to_string()),
        ..Default::default()
    });

    let result = adapter.build_command(&ctx).unwrap();

    assert!(!result
        .args
        .iter()
        .any(|arg| arg.starts_with("model_provider")));
    assert!(!result.env_inject.contains_key("CCPANES_CODEX_API_KEY"));
}

fn login_account_context(account_dir: &Path) -> CliAdapterContext {
    let mut ctx = test_context(Some("codex-test"));
    ctx.provider = Some(crate::CliProvider {
        id: "openai".to_string(),
        name: "OpenAI".to_string(),
        provider_type: "open_ai".to_string(),
        config_dir: Some(account_dir.to_string_lossy().into_owned()),
        ..Default::default()
    });
    ctx
}

/// 会话用了登录账号：Codex 主目录以账号目录为准，不看 CC-Panes 进程自己的环境。
#[test]
fn login_account_session_resolves_codex_home_to_the_account_dir() {
    let account = tempdir().unwrap();
    let ctx = login_account_context(account.path());

    assert_eq!(
        CodexAdapter::codex_home(&ctx),
        Some(account.path().to_path_buf())
    );
    // 没有登录账号时退回进程环境 / ~/.codex。
    assert_eq!(
        CodexAdapter::codex_home(&test_context(None)),
        CodexAdapter::real_codex_home()
    );
}

/// MCP 隔离枚举的是账号目录里的 config.toml（Codex 这次实际加载的那份）。
#[test]
fn login_account_session_enumerates_mcp_servers_from_the_account_config() {
    let account = tempdir().unwrap();
    fs::write(
        account.path().join("config.toml"),
        "[mcp_servers.account-only]\ncommand = \"x\"\n",
    )
    .unwrap();
    let mut ctx = login_account_context(account.path());
    ctx.skip_mcp = false;
    ctx.disable_unlisted_mcp_servers = true;

    let result = CodexAdapter::new().build_command(&ctx).unwrap();

    assert!(
        result
            .args
            .iter()
            .any(|arg| arg == "mcp_servers.account-only.enabled=false"),
        "unlisted server from the account config must be disabled: {:?}",
        result.args
    );
}

/// 只有一个 `CODEX_HOME`：适配器自己不往子进程环境里写它（账号目录由供应商解析层
/// 作为环境变量注入），也不把它塞进命令行参数。
#[test]
fn login_account_session_never_injects_a_second_codex_home() {
    let account = tempdir().unwrap();
    let mut ctx = login_account_context(account.path());
    ctx.skip_mcp = false;
    ctx.skill_mount_paths = vec![account.path().join("skill").to_string_lossy().into_owned()];

    let result = CodexAdapter::new().build_command(&ctx).unwrap();

    assert!(!result.env_inject.contains_key("CODEX_HOME"));
    assert!(!result.env_remove.iter().any(|key| key == "CODEX_HOME"));
    assert!(!result.args.iter().any(|arg| arg.contains("CODEX_HOME")));
}

/// YOLO 信任预写落在账号目录的 config.toml 上；它是指向默认目录的链接时写原件，
/// 链接本身保留（设置继续共享）。
#[cfg(unix)]
#[test]
fn login_account_trust_prewrite_writes_through_the_shared_config_link() {
    let default_home = tempdir().unwrap();
    let account = tempdir().unwrap();
    let shared = default_home.path().join("config.toml");
    fs::write(&shared, "model = \"gpt-5\"\n").unwrap();
    let link = account.path().join("config.toml");
    std::os::unix::fs::symlink(&shared, &link).unwrap();
    let mut ctx = login_account_context(account.path());
    ctx.yolo_mode = true;
    let data = tempdir().unwrap();
    ctx.data_dir = data.path().to_path_buf();

    CodexAdapter::ensure_yolo_local_project_trust(&ctx);

    // 备份落在原件旁边，并登记为我们写的（卸载时可删）。
    let backup = default_home.path().join("config.toml.bak");
    assert!(crate::config_backup::remove_own_backup(data.path(), &backup).unwrap());

    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink(),
        "the shared config link must survive the write"
    );
    let written = fs::read_to_string(&shared).unwrap();
    assert!(written.contains("trust_level"), "{written}");
    assert!(written.contains("model = \"gpt-5\""));
}

#[test]
fn build_command_honors_chat_wire_api_override() {
    // issue #46：只实现 /chat/completions 的中转需要能覆盖 wire_api
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("codex-test"));
    ctx.provider = Some(crate::CliProvider {
        id: "provider/ai".to_string(),
        name: "ai".to_string(),
        provider_type: "open_ai".to_string(),
        api_key: Some("secret-provider-key".to_string()),
        base_url: Some("https://provider.example/v1".to_string()),
        codex_wire_api: Some("chat".to_string()),
        ..Default::default()
    });

    let result = adapter.build_command(&ctx).unwrap();

    assert!(result
        .args
        .iter()
        .any(|arg| { arg == "model_providers.ccpanes_provider_ai.wire_api=\"chat\"" }));
    assert!(!result
        .args
        .iter()
        .any(|arg| { arg == "model_providers.ccpanes_provider_ai.wire_api=\"responses\"" }));
}

#[test]
fn build_command_leaves_local_codex_provider_untouched_without_selection() {
    let adapter = CodexAdapter::new();
    let ctx = test_context(Some("codex-test"));

    let result = adapter.build_command(&ctx).unwrap();

    assert!(!result
        .args
        .iter()
        .any(|arg| arg.starts_with("model_provider=")));
    assert!(!result.env_inject.contains_key("CCPANES_CODEX_API_KEY"));
}

#[test]
fn sync_project_hooks_for_wsl_launch_writes_wsl_command() {
    let dir = tempdir().unwrap();
    let project_path = dir.path();
    let hook_binary =
        PathBuf::from("/mnt/c/Users/wuxiran/AppData/Local/cc-panes/binaries/cc-panes-cli-hook.exe");

    let adapter = CodexAdapter::new();
    let desired = HashMap::from([("session-inject".to_string(), true)]);

    adapter
        .sync_project_hooks_for_wsl_launch(project_path, &hook_binary, &desired)
        .unwrap();

    let config = fs::read_to_string(project_path.join(".codex").join("config.toml")).unwrap();
    let hooks = fs::read_to_string(project_path.join(".codex").join("hooks.json")).unwrap();
    assert!(hooks.contains("if [ -x"));

    // 见上：codex_hooks 受 host codex 版本门控，integration 测试只断言 hooks=true。
    assert!(config.contains("hooks = true"));
    assert!(hooks.contains("/mnt/c/Users/wuxiran"));
    assert!(hooks.contains("session-init"));
}

/// 默认不写提交 / 结束两个 hook（写了会触发 Codex 的信任界面）；打开才写，关掉就删。
#[test]
fn turn_hooks_are_opt_in() {
    let dir = tempdir().unwrap();
    let adapter = CodexAdapter::new();
    let binary = PathBuf::from("/opt/cc-panes-cli-hook");
    let sync = |desired: HashMap<String, bool>| {
        adapter
            .sync_project_hooks_for_wsl_launch(dir.path(), &binary, &desired)
            .unwrap();
        CodexAdapter::read_hooks_json(dir.path()).unwrap()["hooks"].clone()
    };
    let hooks = sync(HashMap::new());
    assert!(hooks["SessionStart"].is_array());
    assert!(hooks["UserPromptSubmit"].is_null() && hooks["Stop"].is_null());

    let hooks = sync(HashMap::from([
        ("prompt-submit".to_string(), true),
        ("turn-end".to_string(), true),
    ]));
    assert!(hooks["UserPromptSubmit"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .contains("prompt-before"));
    assert!(hooks["Stop"][0]["matcher"].is_null());

    let hooks = sync(HashMap::from([("turn-end".to_string(), false)]));
    assert!(hooks["Stop"].is_null());
    assert!(!adapter.project_hook_default_enabled("turn-end"));
    assert!(adapter.project_hook_default_enabled("session-inject"));
}

#[test]
fn cleanup_project_hooks_removes_only_ccpanes_entries() {
    let dir = tempdir().unwrap();
    let hooks_path = dir.path().join(".codex").join("hooks.json");
    fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
    fs::write(
        &hooks_path,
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

    let changed = CodexAdapter::new()
        .cleanup_project_hooks(dir.path())
        .unwrap();

    assert_eq!(changed, vec![hooks_path.clone()]);
    let content = fs::read_to_string(hooks_path).unwrap();
    assert!(!content.contains("cc-panes-cli-hook"));
    assert!(content.contains("user-context-hook"));
}

#[test]
fn apply_hooks_feature_keys_version_gated() {
    // hooks_only=true（Codex >= 0.135）：写新 hooks 键并清除已废弃的 codex_hooks。
    let mut table = toml::value::Table::new();
    table.insert("codex_hooks".to_string(), toml::Value::Boolean(true));
    CodexAdapter::apply_hooks_feature_keys(&mut table, true);
    assert_eq!(table.get("hooks"), Some(&toml::Value::Boolean(true)));
    assert!(
        table.get("codex_hooks").is_none(),
        "legacy codex_hooks must be cleared on Codex >= 0.135"
    );

    // hooks_only=false（旧版 / 版本探测失败）：双写，旧 Codex 不丢 hook。
    let mut table = toml::value::Table::new();
    CodexAdapter::apply_hooks_feature_keys(&mut table, false);
    assert_eq!(table.get("hooks"), Some(&toml::Value::Boolean(true)));
    assert_eq!(table.get("codex_hooks"), Some(&toml::Value::Boolean(true)));
}

#[test]
fn parse_codex_version_extracts_major_minor() {
    assert_eq!(
        CodexAdapter::parse_codex_version("codex-cli 0.136.0"),
        Some((0, 136))
    );
    assert_eq!(
        CodexAdapter::parse_codex_version("codex 0.135.0\n"),
        Some((0, 135))
    );
    assert_eq!(
        CodexAdapter::parse_codex_version("0.134.2 (build abc)"),
        Some((0, 134))
    );
    assert_eq!(CodexAdapter::parse_codex_version("no version here"), None);
}

#[cfg(windows)]
#[test]
fn project_hooks_report_windows_unsupported_reason() {
    let dir = tempdir().unwrap();
    let project_path = dir.path();
    let hook_binary = project_path.join("cc-panes-cli-hook");
    fs::write(&hook_binary, b"hook").unwrap();

    let adapter = CodexAdapter::new();
    let desired = HashMap::from([("session-inject".to_string(), true)]);

    let err = adapter
        .sync_project_hooks(project_path, Some(&hook_binary), &desired)
        .unwrap_err();
    assert_eq!(err.to_string(), TOOL_UNSUPPORTED_ON_WINDOWS);

    let statuses = adapter.get_project_hook_statuses(project_path).unwrap();
    assert!(statuses.iter().all(|status| !status.enabled));
    assert!(statuses.iter().all(|status| !status.supported));
    assert!(statuses
        .iter()
        .all(|status| status.reason.as_deref() == Some(TOOL_UNSUPPORTED_ON_WINDOWS)));
}

#[cfg(not(windows))]
#[test]
fn get_project_hook_statuses_reports_dot_codex_file_conflict() {
    let dir = tempdir().unwrap();
    let project_path = dir.path();
    fs::write(project_path.join(".codex"), b"conflict").unwrap();

    let adapter = CodexAdapter::new();
    let statuses = adapter.get_project_hook_statuses(project_path).unwrap();

    assert!(statuses.iter().all(|status| !status.supported));
    assert!(statuses
        .iter()
        .all(|status| status.reason.as_deref() == Some(DOT_CODEX_FILE_CONFLICT)));
}

#[test]
fn mcp_overrides_use_codex_toml_dotted_keys() {
    let mut args = Vec::new();

    CodexAdapter::push_mcp_url_override(&mut args, "context 7", "http://127.0.0.1:3100/mcp");
    CodexAdapter::push_mcp_enabled_override(&mut args, "ccpanes", false);

    assert_eq!(
        args,
        vec![
            "-c",
            "mcp_servers.\"context 7\".url=\"http://127.0.0.1:3100/mcp\"",
            "-c",
            "mcp_servers.ccpanes.enabled=false",
        ]
    );
}

#[test]
fn workspace_mcp_servers_expand_to_dotted_overrides_and_respect_policy() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex"));
    ctx.skip_mcp = false;
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("t".to_string());
    ctx.workspace_mcp_servers = std::collections::BTreeMap::from([
        (
            "fetch".to_string(),
            serde_json::json!({"command": "npx", "args": ["-y", "fetch"], "env": {"API_KEY": "k"}}),
        ),
        (
            "remote".to_string(),
            serde_json::json!({"type": "http", "url": "https://x/mcp"}),
        ),
        ("broken".to_string(), serde_json::json!({"env": {}})),
        // 同名 shared 优先，工作空间条目不展开
        ("dup".to_string(), serde_json::json!({"command": "local"})),
    ]);
    ctx.shared_mcp_urls
        .insert("dup".to_string(), "http://127.0.0.1:1/mcp".to_string());

    let mut args = Vec::new();
    adapter.push_mcp_overrides(&mut args, &ctx);
    let joined = args.join("\n");
    assert!(joined.contains("mcp_servers.fetch.command=\"npx\""));
    assert!(joined.contains("mcp_servers.fetch.args=[\"-y\", \"fetch\"]"));
    assert!(joined.contains("mcp_servers.fetch.env={API_KEY = \"k\"}"));
    assert!(joined.contains("mcp_servers.fetch.enabled=true"));
    assert!(joined.contains("mcp_servers.remote.url=\"https://x/mcp\""));
    assert!(!joined.contains("mcp_servers.broken"));
    assert!(!joined.contains("mcp_servers.dup.command"));
    assert!(joined.contains("mcp_servers.dup.url=\"http://127.0.0.1:1/mcp\""));

    // 隔离模式：只放行 allowed 里的名字
    ctx.disable_unlisted_mcp_servers = true;
    ctx.allowed_mcp_server_ids = vec!["remote".to_string()];
    let mut args = Vec::new();
    adapter.push_mcp_overrides(&mut args, &ctx);
    let joined = args.join("\n");
    assert!(!joined.contains("mcp_servers.fetch."));
    assert!(joined.contains("mcp_servers.remote.url="));
}

#[test]
fn ccpanes_mcp_overrides_omit_bearer_env_var() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex"));
    ctx.skip_mcp = false;
    ctx.resume_id = None;
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("secret-token".to_string());
    ctx.launch_id = Some("launch-1".to_string());

    let mut args = Vec::new();
    adapter.push_mcp_overrides(&mut args, &ctx);

    assert!(args.iter().any(|arg| arg
        == "mcp_servers.ccpanes.url=\"http://127.0.0.1:37123/mcp?token=secret-token&launchId=launch-1\""));
    assert!(args
        .iter()
        .any(|arg| arg == "mcp_servers.ccpanes.enabled=true"));
    assert!(args
        .iter()
        .any(|arg| arg.starts_with("mcp_servers.ccpanes.enabled_tools=[")));
    assert!(args
        .iter()
        .any(|arg| arg.contains("\"dispatch_task\"") && arg.contains("enabled_tools=")));
    assert!(!args.iter().any(|arg| arg.contains("\"create_workspace\"")));
    assert!(!args.iter().any(|arg| arg.contains("bearer_token_env_var")));
}

#[test]
fn yolo_launch_auto_approves_ccpanes_mcp_tools_only_when_ccpanes_is_configured() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex"));
    ctx.skip_mcp = false;
    ctx.resume_id = None;
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("secret-token".to_string());
    let approve = "mcp_servers.ccpanes.default_tools_approval_mode=\"approve\"";

    let mut default_args = Vec::new();
    adapter.push_mcp_overrides(&mut default_args, &ctx);
    assert!(!default_args.iter().any(|arg| arg == approve));

    ctx.yolo_mode = true;
    let mut yolo_args = Vec::new();
    adapter.push_mcp_overrides(&mut yolo_args, &ctx);
    let index = yolo_args.iter().position(|arg| arg == approve).unwrap();
    assert_eq!(yolo_args[index - 1], "-c");

    // Without a ccpanes transport, a lone approval key would be an invalid server entry.
    ctx.orchestrator_port = None;
    let mut no_server = Vec::new();
    adapter.push_mcp_overrides(&mut no_server, &ctx);
    assert!(!no_server
        .iter()
        .any(|arg| arg.contains("mcp_servers.ccpanes.")));
}

#[test]
fn ccpanes_mcp_proxy_override_is_opt_in_and_precedes_resume() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex"));
    ctx.skip_mcp = false;
    ctx.launch_id = Some("launch/42".to_string());
    let dir = tempdir().unwrap();
    ctx.data_dir = dir.path().to_path_buf();
    // 代理命令必须是平台原生绝对路径（"/opt/..." 在 Windows 上不算绝对路径）
    let proxy_cmd = dir
        .path()
        .join("cc-panes-ctl")
        .to_string_lossy()
        .into_owned();
    ctx.adapter_options
        .insert("mcpProxyEnabled".to_string(), serde_json::json!(true));
    ctx.adapter_options
        .insert("mcpProxyCommand".to_string(), serde_json::json!(proxy_cmd));

    let result = adapter.build_command(&ctx).expect("build command");
    let command_pos = result
        .args
        .iter()
        .position(|arg| arg.contains("mcp_servers.ccpanes.command="))
        .expect("stdio command override");
    let args_override = result
        .args
        .iter()
        .find(|arg| arg.contains("mcp_servers.ccpanes.args="))
        .expect("stdio args override");
    let resume_pos = result
        .args
        .iter()
        .position(|arg| arg == "resume")
        .expect("resume");

    assert!(command_pos < resume_pos, "-c must precede resume");
    assert!(args_override.contains("mcp-proxy"));
    assert!(args_override.contains("launch/42"));
    assert!(!result
        .args
        .iter()
        .any(|arg| arg.contains("mcp_servers.ccpanes.url=")));
    assert!(!result.args.iter().any(|arg| arg.contains("secret-token")));
}

#[test]
fn trust_prewrite_is_disabled_outside_yolo_mode() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    let original = "# user config\nmodel = \"gpt-5\"\n";
    fs::write(&config_path, original).unwrap();

    let changed = CodexAdapter::prewrite_trusted_projects_at(
        &config_path,
        &["/workspace/project".to_string()],
        false,
        None,
    )
    .unwrap();

    assert!(!changed);
    assert_eq!(fs::read_to_string(config_path).unwrap(), original);
}

#[test]
fn trust_prewrite_is_idempotent_and_preserves_existing_toml() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    fs::write(
        &config_path,
        r#"# keep root comment
model = "gpt-5"

# keep project comment
[projects."/workspace/already-trusted"]
trust_level = "trusted"

[mcp_servers.fetch]
url = "https://example.com/mcp"
"#,
    )
    .unwrap();
    let trust_keys = vec![
        "/workspace/already-trusted".to_string(),
        "/workspace/new-project".to_string(),
    ];

    assert!(
        CodexAdapter::prewrite_trusted_projects_at(&config_path, &trust_keys, true, None).unwrap()
    );
    let first_write = fs::read_to_string(&config_path).unwrap();
    assert!(
        !CodexAdapter::prewrite_trusted_projects_at(&config_path, &trust_keys, true, None).unwrap()
    );
    let second_write = fs::read_to_string(&config_path).unwrap();

    assert_eq!(second_write, first_write);
    assert!(first_write.contains("# keep root comment"));
    assert!(first_write.contains("# keep project comment"));
    assert!(first_write.contains("[mcp_servers.fetch]"));
    let parsed = first_write.parse::<toml::Value>().unwrap();
    let projects = parsed
        .get("projects")
        .and_then(toml::Value::as_table)
        .unwrap();
    assert_eq!(projects.len(), 2);
    assert_eq!(
        projects["/workspace/new-project"]["trust_level"].as_str(),
        Some("trusted")
    );
}

#[test]
fn trust_prewrite_serializes_windows_and_wsl_project_keys() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    let trust_keys = vec![
        r"D:\Work Trees\cc-book-wt-trust".to_string(),
        "/mnt/d/Work Trees/cc-book-wt-trust".to_string(),
    ];

    assert!(
        CodexAdapter::prewrite_trusted_projects_at(&config_path, &trust_keys, true, None).unwrap()
    );

    let parsed = fs::read_to_string(config_path)
        .unwrap()
        .parse::<toml::Value>()
        .unwrap();
    let projects = parsed
        .get("projects")
        .and_then(toml::Value::as_table)
        .unwrap();
    for trust_key in trust_keys {
        assert_eq!(
            projects[&trust_key]["trust_level"].as_str(),
            Some("trusted")
        );
    }
}

#[test]
fn trust_prewrite_preserves_explicit_untrusted_decision() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    fs::write(
        &config_path,
        "[projects.\"/workspace/project\"]\ntrust_level = \"untrusted\"\n",
    )
    .unwrap();

    assert!(!CodexAdapter::prewrite_trusted_projects_at(
        &config_path,
        &["/workspace/project".to_string()],
        true,
        None,
    )
    .unwrap());

    let parsed = fs::read_to_string(config_path)
        .unwrap()
        .parse::<toml::Value>()
        .unwrap();
    assert_eq!(
        parsed["projects"]["/workspace/project"]["trust_level"].as_str(),
        Some("untrusted")
    );
}

#[test]
fn trust_prewrite_marks_entries_and_backs_up_existing_config() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    let original = "model = \"gpt-5\"\n";
    fs::write(&config_path, original).unwrap();

    assert!(CodexAdapter::prewrite_trusted_projects_at(
        &config_path,
        &["/workspace/project".to_string()],
        true,
        None,
    )
    .unwrap());

    let written = fs::read_to_string(&config_path).unwrap();
    assert!(
        written.contains("managed by cc-panes"),
        "trust entry must carry ownership marker: {written}"
    );
    // 首次改动前留底，且留的是改动前的原文
    let backup = fs::read_to_string(dir.path().join("config.toml.bak")).unwrap();
    assert_eq!(backup, original);

    // 再跑一次不重复备份（.bak 保留最早状态）
    assert!(!CodexAdapter::prewrite_trusted_projects_at(
        &config_path,
        &["/workspace/project".to_string()],
        true,
        None,
    )
    .unwrap());
    assert_eq!(
        fs::read_to_string(dir.path().join("config.toml.bak")).unwrap(),
        original
    );
}

#[test]
fn cleanup_removes_only_marked_trust_entries() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    // 用户手写的 trust（无标记）+ CC-Panes 写入的 trust（经 prewrite 带标记）
    fs::write(
        &config_path,
        "[projects.\"/workspace/user-own\"]\ntrust_level = \"trusted\"\n",
    )
    .unwrap();
    assert!(CodexAdapter::prewrite_trusted_projects_at(
        &config_path,
        &["/workspace/ccpanes-added".to_string()],
        true,
        None,
    )
    .unwrap());

    assert!(CodexAdapter::remove_ccpanes_injections_at(&config_path).unwrap());

    let parsed = fs::read_to_string(&config_path)
        .unwrap()
        .parse::<toml::Value>()
        .unwrap();
    let projects = parsed
        .get("projects")
        .and_then(toml::Value::as_table)
        .unwrap();
    assert_eq!(
        projects["/workspace/user-own"]["trust_level"].as_str(),
        Some("trusted"),
        "user-owned trust must survive cleanup"
    );
    assert!(
        !projects.contains_key("/workspace/ccpanes-added"),
        "cc-panes trust entry must be removed entirely"
    );

    // 幂等：无残留可清时返回 false 且文件不动
    let before = fs::read_to_string(&config_path).unwrap();
    assert!(!CodexAdapter::remove_ccpanes_injections_at(&config_path).unwrap());
    assert_eq!(fs::read_to_string(&config_path).unwrap(), before);
}

#[test]
fn wsl_trust_keys_follow_codex_worktree_gitdir_resolution() {
    let cwd = "/mnt/d/04_workspace_rust/cc-book-wt-trust";

    assert_eq!(
        CodexAdapter::wsl_project_trust_keys(
            cwd,
            Some("gitdir: D:/04_workspace_rust/cc-book/.git/worktrees/cc-book-wt-trust\n"),
        ),
        // 盘符 gitdir 先转成 WSL 视角，不再拼成 `{cwd}/D:/...` 的脏 key
        vec![
            cwd.to_string(),
            "/mnt/d/04_workspace_rust/cc-book".to_string(),
        ]
    );
    assert_eq!(
        CodexAdapter::wsl_project_trust_keys(
            cwd,
            Some("gitdir: \\\\wsl.localhost\\Ubuntu\\home\\u\\cc-book\\.git\\worktrees\\wt\n"),
        ),
        vec![cwd.to_string(), "/home/u/cc-book".to_string()]
    );
    assert_eq!(
        CodexAdapter::wsl_project_trust_keys(
            cwd,
            Some("gitdir: /mnt/d/04_workspace_rust/cc-book/.git/worktrees/cc-book-wt-trust\n",),
        ),
        vec![
            cwd.to_string(),
            "/mnt/d/04_workspace_rust/cc-book".to_string(),
        ]
    );
}

#[test]
fn dirty_wsl_trust_keys_are_detected() {
    for dirty in [
        "/mnt/d/wt/D:/04_workspace_rust/cc-book",
        "/x/D:/y",
        "/x/D:",
        "/mnt/c/mnt/d",
        "/mnt/c/mnt/d/repo",
    ] {
        assert!(CodexAdapter::is_dirty_wsl_trust_key(dirty), "{dirty}");
    }
    for clean in [
        "/mnt/d/04_workspace_rust/cc-book",
        "/home/u/mnt/a/foo",
        "/home/u/repo",
        "/mnt/c",
        "/mnt/data/mnt/d",
    ] {
        assert!(!CodexAdapter::is_dirty_wsl_trust_key(clean), "{clean}");
    }
}

#[test]
fn wsl_trust_keys_never_emit_dirty_keys() {
    // 相对 gitdir 解析出带盘符的路径时，护栏拦下，只保留 cwd 本身
    let keys = CodexAdapter::wsl_project_trust_keys(
        "/mnt/d/wt",
        Some("gitdir: ../x/D:/repo/.git/worktrees/wt\n"),
    );
    assert_eq!(keys, vec!["/mnt/d/wt".to_string()]);
}

#[test]
fn cleanup_removes_only_marked_dirty_trust_keys_with_backup() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    fs::write(
        &config_path,
        r#"model = "gpt-5"

[projects."/mnt/d/wt/D:/04_workspace_rust/cc-book"]
trust_level = "trusted" # managed by cc-panes

[projects."/mnt/c/mnt/d"]
trust_level = "trusted"

[projects."/mnt/d/04_workspace_rust/cc-book"]
trust_level = "trusted" # managed by cc-panes
"#,
    )
    .unwrap();

    assert_eq!(
        CodexAdapter::cleanup_dirty_wsl_trust_keys_at(&config_path).unwrap(),
        1
    );
    let written = fs::read_to_string(&config_path).unwrap();
    assert!(!written.contains("/mnt/d/wt/D:/"));
    assert!(
        written.contains(r#"[projects."/mnt/c/mnt/d"]"#),
        "unmarked dirty key is kept"
    );
    assert!(written.contains(r#"[projects."/mnt/d/04_workspace_rust/cc-book"]"#));
    assert!(written.contains(r#"model = "gpt-5""#));

    let backups = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("config.toml.bak-")
        })
        .count();
    assert_eq!(backups, 1);

    // 幂等：再跑一次没有可删的，不再写文件、不再备份
    assert_eq!(
        CodexAdapter::cleanup_dirty_wsl_trust_keys_at(&config_path).unwrap(),
        0
    );
}

#[test]
fn stale_global_ccpanes_config_is_removed_with_backup() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    fs::write(
        &config_path,
        r#"# keep root comment
model = "gpt-5"

[mcp_servers.fetch]
url = "http://127.0.0.1:3000/mcp"

# stale CC-Panes entry
[mcp_servers.ccpanes]
bearer_token_env_var = "CC_PANES_API_TOKEN"
url = "http://127.0.0.1:37123/mcp?token=redacted"
"#,
    )
    .unwrap();

    assert!(CodexAdapter::migrate_stale_global_ccpanes_mcp_config_at(&config_path, None).unwrap());

    let migrated = fs::read_to_string(&config_path).unwrap();
    assert!(migrated.contains("# keep root comment"));
    assert!(migrated.contains("[mcp_servers.fetch]"));
    assert!(!migrated.contains("[mcp_servers.ccpanes]"));
    assert!(!migrated.contains("CC_PANES_API_TOKEN"));

    let backup_path = CodexAdapter::sibling_path_with_suffix(&config_path, ".bak");
    let backup = fs::read_to_string(backup_path).unwrap();
    assert!(backup.contains("[mcp_servers.ccpanes]"));
    assert!(backup.contains("CC_PANES_API_TOKEN"));
}

/// 迁移以前会用 `fs::copy` 覆盖用户自己的 `config.toml.bak`。
#[test]
fn stale_migration_keeps_an_existing_user_backup() {
    let dir = tempdir().unwrap();
    let data = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    let backup_path = dir.path().join("config.toml.bak");
    fs::write(
        &config_path,
        "[mcp_servers.ccpanes]\nbearer_token_env_var = \"CC_PANES_API_TOKEN\"\n",
    )
    .unwrap();
    fs::write(&backup_path, "# mine\n").unwrap();

    assert!(CodexAdapter::migrate_stale_global_ccpanes_mcp_config_at(
        &config_path,
        Some(data.path())
    )
    .unwrap());

    assert!(!fs::read_to_string(&config_path)
        .unwrap()
        .contains("ccpanes"));
    assert_eq!(fs::read_to_string(&backup_path).unwrap(), "# mine\n");
    assert!(!crate::config_backup::remove_own_backup(data.path(), &backup_path).unwrap());
}

#[test]
fn non_matching_global_ccpanes_config_is_preserved() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    fs::write(
        &config_path,
        r#"[mcp_servers.ccpanes]
url = "https://example.com/mcp"
bearer_token_env_var = "USER_TOKEN"
"#,
    )
    .unwrap();

    assert!(!CodexAdapter::migrate_stale_global_ccpanes_mcp_config_at(&config_path, None).unwrap());

    let migrated = fs::read_to_string(&config_path).unwrap();
    assert!(migrated.contains("[mcp_servers.ccpanes]"));
    assert!(migrated.contains("USER_TOKEN"));
    assert!(!CodexAdapter::sibling_path_with_suffix(&config_path, ".bak").exists());
}

#[test]
fn developer_instructions_override_uses_codex_cli_config() {
    let mut args = Vec::new();

    CodexAdapter::push_developer_instructions_override(&mut args, "CC-Panes launch profile skill");

    assert_eq!(
        args,
        vec![
            "-c",
            "developer_instructions=\"CC-Panes launch profile skill\""
        ]
    );
}

#[test]
fn build_command_injects_reasoning_effort_before_resume() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    ctx.adapter_options
        .insert("effort".to_string(), serde_json::json!("high"));

    let result = adapter.build_command(&ctx).unwrap();

    let effort_pos = result
        .args
        .iter()
        .position(|arg| arg == "model_reasoning_effort=high")
        .expect("effort override present");
    assert_eq!(result.args[effort_pos - 1], "-c");
    let resume_pos = result
        .args
        .iter()
        .position(|arg| arg == "resume")
        .expect("resume subcommand present");
    assert!(effort_pos < resume_pos, "-c must precede resume subcommand");
}

fn screen_mode_args(screen_mode: Option<&str>) -> Vec<String> {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    if let Some(mode) = screen_mode {
        ctx.adapter_options
            .insert("screenMode".to_string(), serde_json::json!(mode));
    }
    adapter.build_command(&ctx).unwrap().args
}

#[test]
fn build_command_injects_fullscreen_screen_mode_before_resume_by_default() {
    let args = screen_mode_args(None);

    let mode_pos = args
        .iter()
        .position(|arg| arg == "tui.fullscreen_transcript=true")
        .expect("screen mode override present");
    assert_eq!(args[mode_pos - 1], "-c");
    let resume_pos = args
        .iter()
        .position(|arg| arg == "resume")
        .expect("resume subcommand present");
    assert!(mode_pos < resume_pos, "-c must precede resume subcommand");
}

fn perf_args(lightweight: Option<bool>, low_spec: Option<bool>) -> Vec<String> {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    if let Some(value) = lightweight {
        ctx.adapter_options.insert(
            crate::CODEX_LIGHTWEIGHT_OPTION.to_string(),
            serde_json::json!(value),
        );
    }
    if let Some(value) = low_spec {
        ctx.adapter_options.insert(
            crate::CODEX_LOW_SPEC_OPTION.to_string(),
            serde_json::json!(value),
        );
    }
    adapter.build_command(&ctx).unwrap().args
}

#[test]
fn build_command_lightweight_option_disables_animations_and_auto_recap_before_resume() {
    let args = perf_args(Some(true), None);

    let anim_pos = args
        .iter()
        .position(|arg| arg == "tui.animations=false")
        .expect("animations override present");
    assert_eq!(args[anim_pos - 1], "-c");
    let recap_pos = args
        .iter()
        .position(|arg| arg == "tui.auto_recap=false")
        .expect("auto_recap override present");
    assert_eq!(args[recap_pos - 1], "-c");
    let resume_pos = args.iter().position(|arg| arg == "resume").unwrap();
    assert!(anim_pos < resume_pos && recap_pos < resume_pos);
    assert!(!args
        .iter()
        .any(|arg| arg.starts_with("agents.max_concurrent_threads_per_session")));
}

#[test]
fn build_command_low_spec_option_caps_agent_threads() {
    let args = perf_args(None, Some(true));

    assert!(args
        .iter()
        .any(|arg| arg == "agents.max_concurrent_threads_per_session=2"));
    assert!(!args.iter().any(|arg| arg.starts_with("tui.animations")));
}

#[test]
fn build_command_without_perf_options_or_with_false_injects_nothing() {
    for args in [perf_args(None, None), perf_args(Some(false), Some(false))] {
        assert!(!args.iter().any(|arg| arg.starts_with("tui.animations")));
        assert!(!args.iter().any(|arg| arg.starts_with("tui.auto_recap")));
        assert!(!args
            .iter()
            .any(|arg| arg.starts_with("agents.max_concurrent_threads_per_session")));
    }
}

/// 决策回归：并行度环境靠 Codex 默认 `inherit="all"` 进 shell 工具，绝不用
/// `-c shell_environment_policy.set.*` 再写一遍（见 push_tui_perf_overrides 文档）。
#[test]
fn build_command_never_emits_shell_environment_policy_overrides() {
    for args in [perf_args(None, None), perf_args(Some(true), Some(true))] {
        assert!(
            !args
                .iter()
                .any(|arg| arg.contains("shell_environment_policy")),
            "unexpected shell_environment_policy override in {args:?}"
        );
    }
}

#[test]
fn build_command_screen_mode_option_variants() {
    // (screenMode 选项, 期望注入的 override；None = 不注入)
    let cases = [
        // 显式选项覆盖默认
        ("scrollback", Some("tui.fullscreen_transcript=false")),
        // inherit 跳过注入
        ("inherit", None),
        // 非法值回落 fullscreen
        ("bogus", Some("tui.fullscreen_transcript=true")),
    ];
    for (mode, expected) in cases {
        let args = screen_mode_args(Some(mode));
        match expected {
            Some(arg) => assert!(args.iter().any(|a| a == arg), "{mode}: {args:?}"),
            None => assert!(
                !args
                    .iter()
                    .any(|a| a.starts_with("tui.fullscreen_transcript")),
                "{mode}: {args:?}"
            ),
        }
    }
}

#[test]
fn build_command_maps_max_effort_to_xhigh() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    ctx.adapter_options
        .insert("effort".to_string(), serde_json::json!("max"));

    let result = adapter.build_command(&ctx).unwrap();

    assert!(result
        .args
        .iter()
        .any(|arg| arg == "model_reasoning_effort=xhigh"));
    assert!(!result
        .args
        .iter()
        .any(|arg| arg.contains("model_reasoning_effort=max")));
}

#[test]
fn build_command_places_extra_args_before_resume_subcommand() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    ctx.adapter_options
        .insert("extraArgs".to_string(), serde_json::json!(["--foo", "bar"]));

    let result = adapter.build_command(&ctx).unwrap();

    let foo_pos = result
        .args
        .iter()
        .position(|arg| arg == "--foo")
        .expect("extra arg present");
    assert_eq!(result.args[foo_pos + 1], "bar");
    let resume_pos = result
        .args
        .iter()
        .position(|arg| arg == "resume")
        .expect("resume subcommand present");
    assert!(foo_pos < resume_pos, "extraArgs must precede resume");
    assert_eq!(result.args.last().map(String::as_str), Some("hello"));
}

#[test]
fn yolo_mode_arg_uses_codex_bypass_flag() {
    let mut args = Vec::new();

    CodexAdapter::push_yolo_mode_arg(&mut args);

    assert_eq!(
        args,
        vec!["--dangerously-bypass-approvals-and-sandbox".to_string()]
    );
}

#[test]
fn copy_sessions_tree_migrates_by_relative_path_and_skips_existing() {
    let legacy = tempdir().unwrap();
    let real = tempdir().unwrap();

    // 旧隔离目录的 sessions 子树：sessions/2026/05/30/rollout-a.jsonl
    let leg_day = legacy.path().join("2026").join("05").join("30");
    fs::create_dir_all(&leg_day).unwrap();
    fs::write(leg_day.join("rollout-a.jsonl"), "legacy-a").unwrap();
    fs::write(leg_day.join("rollout-b.jsonl"), "legacy-b").unwrap();

    // 真实 home 已存在同相对路径的 rollout-b（内容不同），迁移须跳过、不覆盖
    let real_day = real.path().join("2026").join("05").join("30");
    fs::create_dir_all(&real_day).unwrap();
    fs::write(real_day.join("rollout-b.jsonl"), "REAL-b").unwrap();

    CodexAdapter::copy_sessions_tree(legacy.path(), real.path());

    // 新文件按原相对路径补齐
    assert_eq!(
        fs::read_to_string(real_day.join("rollout-a.jsonl")).unwrap(),
        "legacy-a"
    );
    // 已存在的不被覆盖
    assert_eq!(
        fs::read_to_string(real_day.join("rollout-b.jsonl")).unwrap(),
        "REAL-b"
    );
}

#[test]
fn mcp_isolation_disables_configured_servers_outside_allowlist() {
    let mut args = Vec::new();
    let configured = BTreeSet::from([
        "ccpanes".to_string(),
        "fetch".to_string(),
        "chrome-devtools-windows".to_string(),
        "Desktop Commander".to_string(),
    ]);

    CodexAdapter::push_mcp_isolation_overrides_for_names(
        &mut args,
        &["ccpanes".to_string(), "fetch".to_string()],
        configured,
    );

    assert_eq!(
        args,
        vec![
            "-c",
            "mcp_servers.\"Desktop Commander\".enabled=false",
            "-c",
            "mcp_servers.chrome-devtools-windows.enabled=false",
        ]
    );
}

// ============ cc-pane 抽象事件映射测试 ============

#[test]
fn map_cc_pane_event_covers_only_verified_events() {
    let a = CodexAdapter::new();
    // 支持的事件
    assert!(a.map_cc_pane_event(&CcPaneEvent::SessionInit).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::SessionResume).is_some());
    assert!(a
        .map_cc_pane_event(&CcPaneEvent::ToolAfter(ToolMatcher::any()))
        .is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::PromptBefore).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::TurnEnd).is_some());

    // 不支持的事件应返回 None
    assert!(a.map_cc_pane_event(&CcPaneEvent::SessionEnd).is_none());
    assert!(a
        .map_cc_pane_event(&CcPaneEvent::ToolBefore(ToolMatcher::any()))
        .is_none());
    assert!(a.map_cc_pane_event(&CcPaneEvent::BeforeCompact).is_none());
    assert!(a.map_cc_pane_event(&CcPaneEvent::WaitingInput).is_none());
    assert!(a.map_cc_pane_event(&CcPaneEvent::Error).is_none());
}

#[test]
fn unsupported_cc_pane_event_reason_nonempty_for_unsupported() {
    let a = CodexAdapter::new();
    // 支持的事件 reason 应为 None
    assert!(a
        .unsupported_cc_pane_event_reason(&CcPaneEvent::SessionInit)
        .is_none());
    // 不支持的事件 reason 应非空
    let reason = a.unsupported_cc_pane_event_reason(&CcPaneEvent::SessionEnd);
    assert!(reason.is_some() && !reason.unwrap().is_empty());
}

#[test]
fn build_command_creates_native_fork_without_resuming_parent() {
    let mut ctx = test_context(Some("fixture-cli"));
    ctx.resume_id = None;
    ctx.adapter_options
        .insert("forkSessionId".into(), serde_json::json!("parent-id"));
    let result = CodexAdapter::new().build_command(&ctx).unwrap();
    assert!(result.args.windows(2).any(|p| p == ["fork", "parent-id"]));
    assert!(!result.args.iter().any(|p| p == "resume"));
}

#[test]
fn hub_covered_names_only_disable_sections_the_user_config_has() {
    let configured = BTreeSet::from(["fetch".to_string(), "mine".to_string()]);
    let covered = vec!["fetch".to_string(), "chrome".to_string()];
    assert_eq!(
        CodexAdapter::hub_covered_names_to_disable(&covered, &configured),
        vec!["fetch".to_string()]
    );
    assert!(CodexAdapter::hub_covered_names_to_disable(&[], &configured).is_empty());
}

/// 恢复会话不能被启动更新菜单挡住；新会话照常提示更新。
#[test]
fn resume_skips_the_startup_update_menu() {
    const SKIP: &str = "check_for_update_on_startup=false";
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex"));
    let args = |ctx: &CliAdapterContext| {
        let input = LaunchArgsInput::local(ctx);
        adapter.launch_args(&input).unwrap().args
    };

    let resumed = args(&ctx);
    let at = resumed.iter().position(|arg| arg == SKIP).unwrap();
    assert_eq!(resumed[at - 1], "-c");
    assert!(at < resumed.iter().position(|arg| arg == "resume").unwrap());

    ctx.resume_id = None;
    assert!(!args(&ctx).iter().any(|arg| arg == SKIP));
}
