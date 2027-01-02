use super::*;
use serde_json::json;
use std::collections::HashMap;

pub(crate) fn context() -> CliAdapterContext {
    CliAdapterContext {
        session_id: "session-1".to_string(),
        project_path: "C:\\project".to_string(),
        workspace_path: None,
        provider: None,
        executable_override: Some("agy-test".to_string()),
        adapter_options: HashMap::new(),
        resume_id: None,
        issued_session_id: None,
        skip_mcp: false,
        skip_ccpanes_mcp: false,
        yolo_mode: false,
        append_system_prompt: None,
        initial_prompt: None,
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
fn bare_launch_enters_interactive_tui_without_args() {
    let result = AntigravityAdapter::new().build_command(&context()).unwrap();

    assert_eq!(result.command, "agy-test");
    assert!(result.args.is_empty());
    // 只注入 OSC 7501 开关；开发者自己设过 AGY_CLI_OSC7501 时不覆盖（与其取值无关）
    assert_eq!(
        result.env_inject,
        osc7501_env().into_iter().collect::<HashMap<_, _>>(),
        "only the OSC 7501 terminal-status switch is injected"
    );
    assert!(result.env_remove.is_empty());
}

#[test]
fn osc7501_switch_respects_a_user_value() {
    assert_eq!(
        osc7501_env_given(None),
        Some(("AGY_CLI_OSC7501".to_string(), "on".to_string()))
    );
    assert_eq!(osc7501_env_given(Some("off".into())), None);
}

/// 显式启动目录下发给 hook（resume 目录的第一退路）；没有显式目录时不下发。
#[test]
fn explicit_launch_cwd_is_passed_to_the_hook_env() {
    let mut ctx = context();
    ctx.adapter_options
        .insert(crate::LAUNCH_CWD_OPTION.to_string(), json!("/work/app/sub"));
    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();
    assert_eq!(
        result
            .env_inject
            .get(ANTIGRAVITY_LAUNCH_CWD_ENV)
            .map(String::as_str),
        Some("/work/app/sub")
    );
    let result = AntigravityAdapter::new().build_command(&context()).unwrap();
    assert!(!result.env_inject.contains_key(ANTIGRAVITY_LAUNCH_CWD_ENV));
}

#[test]
fn yolo_maps_to_dangerously_skip_permissions() {
    let mut ctx = context();
    ctx.yolo_mode = true;

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(result.args, vec!["--dangerously-skip-permissions"]);
}

#[test]
fn initial_prompt_uses_interactive_flag_not_headless_print() {
    let mut ctx = context();
    ctx.initial_prompt = Some("Inspect the issue".to_string());

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(
        result.args,
        vec!["--prompt-interactive", "Inspect the issue"]
    );
    assert!(
        !result
            .args
            .iter()
            .any(|arg| arg == "-p" || arg == "--print"),
        "-p is headless print mode and exits after one turn"
    );
}

#[test]
fn blank_initial_prompt_is_ignored() {
    let mut ctx = context();
    ctx.initial_prompt = Some("   ".to_string());

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert!(result.args.is_empty());
}

#[test]
fn unknown_effort_values_are_ignored() {
    let mut ctx = context();
    ctx.adapter_options
        .insert("effort".to_string(), json!("default"));

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert!(result.args.is_empty());
    assert!(!result.env_inject.keys().any(|key| key != "AGY_CLI_OSC7501"));
}

/// 派发指定的模型与推理强度只作用于本次会话：`--model` / `--effort`，不读也不改 agy 里选中的模型。
#[test]
fn requested_model_and_effort_are_passed_for_this_session() {
    let dir = tempfile::tempdir().unwrap();
    let provider = login_provider_with_model(dir.path(), "Gemini 4 Carbon (Medium)");
    let settings = dir.path().join("antigravity-cli").join("settings.json");
    let before = std::fs::read_to_string(&settings).unwrap();
    let mut ctx = effort_ctx(provider, "xhigh");
    ctx.session_id = "agy-model-session".to_string();
    ctx.adapter_options
        .insert("__ccpanesModelId".to_string(), json!("gemini-4-neon"));

    let args = AntigravityAdapter::new().build_command(&ctx).unwrap().args;

    assert!(
        args.windows(4)
            .any(|w| w == ["--model", "gemini-4-neon", "--effort", "xhigh"]),
        "{args:?}"
    );
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), before);
    assert!(crate::launch_notices::take("agy-model-session").is_empty());
}

/// 做不到的推理强度不静默丢：推一条 launchOptionAdjusted 启动提示。
#[test]
fn adjusted_effort_is_reported_as_a_launch_notice() {
    let mut ctx = context();
    ctx.session_id = "agy-effort-conflict".to_string();
    ctx.adapter_options.insert(
        "__ccpanesModelId".to_string(),
        json!("gemini-4-carbon-medium"),
    );
    ctx.adapter_options
        .insert("effort".to_string(), json!("high"));

    let args = AntigravityAdapter::new().build_command(&ctx).unwrap().args;

    assert_eq!(args, vec!["--model", "gemini-4-carbon-medium"]);
    let notices = crate::launch_notices::take("agy-effort-conflict");
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(
        notices[0].kind,
        crate::launch_notices::LAUNCH_OPTION_ADJUSTED
    );
    assert_eq!(notices[0].reason, "effortConflictsWithModel");
    assert!(notices[0].message.contains("gemini-4-carbon-medium"));
}

#[test]
fn resume_yolo_extra_args_and_prompt_keep_flag_order() {
    let mut ctx = context();
    ctx.resume_id = Some("conv-123".to_string());
    ctx.yolo_mode = true;
    ctx.initial_prompt = Some("continue".to_string());
    ctx.adapter_options
        .insert("extraArgs".to_string(), json!(["--sandbox"]));

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(
        result.args,
        vec![
            "--conversation",
            "conv-123",
            "--dangerously-skip-permissions",
            "--sandbox",
            "--prompt-interactive",
            "continue"
        ]
    );
}

#[test]
fn blank_resume_id_is_ignored() {
    let mut ctx = context();
    ctx.resume_id = Some("   ".to_string());

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert!(result.args.is_empty());
}

fn gemini_provider(config_dir: Option<&str>) -> crate::CliProvider {
    crate::CliProvider {
        id: "p-gemini".to_string(),
        name: "Gemini".to_string(),
        provider_type: "gemini".to_string(),
        api_key: config_dir.is_none().then(|| "AIza-test".to_string()),
        base_url: None,
        region: None,
        project_id: None,
        aws_profile: None,
        config_dir: config_dir.map(str::to_string),
        codex_wire_api: None,
        is_default: false,
        disable_telemetry: false,
    }
}

#[test]
fn login_account_points_agy_at_its_directory_with_gemini_dir_flag() {
    let dir = tempfile::tempdir().unwrap();
    let account_dir = dir.path().to_string_lossy().into_owned();
    let mut ctx = context();
    ctx.provider = Some(gemini_provider(Some(&account_dir)));
    ctx.yolo_mode = true;

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(
        result.args,
        vec![
            "--gemini_dir".to_string(),
            account_dir,
            "--dangerously-skip-permissions".to_string()
        ]
    );
}

/// 密钥账号：`GEMINI_API_KEY` 由通用环境变量层注入，适配器只打开 Gemini API 直连。
#[test]
fn key_account_switches_model_provider_to_gemini_for_this_session() {
    let mut ctx = context();
    ctx.provider = Some(gemini_provider(None));

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(
        result.args,
        vec!["--settings", r#"{"modelProvider":"gemini"}"#]
    );
    assert!(!result.env_inject.keys().any(|key| key != "AGY_CLI_OSC7501"));
}

/// 默认登录（没有目录、没有密钥）：不加参数，用 agy 自己的登录。
#[test]
fn default_login_adds_no_args() {
    let mut provider = gemini_provider(None);
    provider.api_key = None;
    assert!(antigravity_provider_args(Some(&provider)).is_empty());
    assert!(antigravity_provider_args(None).is_empty());
}

#[test]
fn effort_clamps_to_the_selected_models_levels() {
    let carbon = Some("Gemini 4 Carbon (Medium)");
    assert_eq!(antigravity_effort_for_model("low", carbon), Some("low"));
    assert_eq!(antigravity_effort_for_model("HIGH", carbon), Some("high"));
    assert_eq!(antigravity_effort_for_model("xhigh", carbon), Some("high"));
    assert_eq!(antigravity_effort_for_model("max", carbon), Some("high"));

    let neon = Some("Gemini 4 Neon (High)");
    assert_eq!(antigravity_effort_for_model("xhigh", neon), Some("xhigh"));
    assert_eq!(antigravity_effort_for_model("max", neon), Some("xhigh"));
    let hydrogen = Some("gemini-4-hydrogen-low");
    assert_eq!(antigravity_effort_for_model("max", hydrogen), Some("xhigh"));

    let claude = Some("Claude Opus 5.5 (Low)");
    assert_eq!(antigravity_effort_for_model("max", claude), Some("high"));

    // Orchestrator 没有档位变体：传了会让 agy 直接退出
    assert_eq!(
        antigravity_effort_for_model("high", Some("Orchestrator (Carbon)")),
        None
    );
    // 没选过模型：agy 默认 Carbon，low..high
    assert_eq!(antigravity_effort_for_model("max", None), Some("high"));
    assert_eq!(antigravity_effort_for_model("turbo", None), None);
    // 认不出的模型：不传
    assert_eq!(
        antigravity_effort_for_model("low", Some("Gemini 9 Quasar")),
        None
    );
}

fn login_provider_with_model(dir: &std::path::Path, model: &str) -> crate::CliProvider {
    let settings_dir = dir.join("antigravity-cli");
    std::fs::create_dir_all(&settings_dir).unwrap();
    std::fs::write(
        settings_dir.join("settings.json"),
        serde_json::to_string(&json!({ "model": model })).unwrap(),
    )
    .unwrap();
    gemini_provider(Some(&dir.to_string_lossy()))
}

#[test]
fn effort_option_reads_the_selected_model_from_the_account_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = context();
    ctx.provider = Some(login_provider_with_model(
        dir.path(),
        "Gemini 4 Neon (High)",
    ));
    ctx.adapter_options
        .insert("effort".to_string(), json!("max"));

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(
        &result.args[2..],
        &["--effort".to_string(), "xhigh".to_string()]
    );
}

#[test]
fn effort_option_is_dropped_for_models_without_levels() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = context();
    ctx.provider = Some(login_provider_with_model(
        dir.path(),
        "Orchestrator (Carbon)",
    ));
    ctx.adapter_options
        .insert("effort".to_string(), json!("high"));

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert!(!result.args.iter().any(|arg| arg == "--effort"));
}

fn effort_args(ctx: &CliAdapterContext) -> Vec<String> {
    let args = AntigravityAdapter::new().build_command(ctx).unwrap().args;
    match args.iter().position(|arg| arg == "--effort") {
        Some(index) => args[index..index + 2].to_vec(),
        None => Vec::new(),
    }
}

fn effort_ctx(provider: crate::CliProvider, effort: &str) -> CliAdapterContext {
    let mut ctx = context();
    ctx.provider = Some(provider);
    ctx.adapter_options
        .insert("effort".to_string(), json!(effort));
    ctx
}

/// 审阅 #4：认不出的模型不再按 low..high 猜（`-p` 下传错档位直接退出），不传 `--effort`。
#[test]
fn effort_is_omitted_for_unknown_models() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = effort_ctx(
        login_provider_with_model(dir.path(), "Gemini 9 Quasar (Preview)"),
        "low",
    );
    assert!(effort_args(&ctx).is_empty());
}

/// 设置文件读不了 / 解析失败 → 不传；文件不存在 = agy 用默认模型（Carbon，low..high）。
#[test]
fn effort_distinguishes_missing_unreadable_and_corrupt_settings() {
    let missing = tempfile::tempdir().unwrap();
    let ctx = effort_ctx(
        gemini_provider(Some(&missing.path().to_string_lossy())),
        "max",
    );
    assert_eq!(effort_args(&ctx), vec!["--effort", "high"]);

    let corrupt = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(corrupt.path().join("antigravity-cli")).unwrap();
    std::fs::write(
        corrupt.path().join("antigravity-cli/settings.json"),
        "{oops",
    )
    .unwrap();
    let ctx = effort_ctx(
        gemini_provider(Some(&corrupt.path().to_string_lossy())),
        "low",
    );
    assert!(effort_args(&ctx).is_empty());

    let unreadable = tempfile::tempdir().unwrap();
    // 目录冒充文件：read_to_string 报错（不是 NotFound）
    std::fs::create_dir_all(unreadable.path().join("antigravity-cli/settings.json")).unwrap();
    let ctx = effort_ctx(
        gemini_provider(Some(&unreadable.path().to_string_lossy())),
        "low",
    );
    assert!(effort_args(&ctx).is_empty());
}

/// extraArgs 里指定了模型：按它收敛，而不是按 agy 里选中的模型。
#[test]
fn effort_clamps_to_a_model_given_in_extra_args() {
    let dir = tempfile::tempdir().unwrap();
    let provider = login_provider_with_model(dir.path(), "Gemini 4 Carbon (Medium)");
    for extra in [
        json!(["--model", "gemini-4-neon"]),
        json!(["--model=gemini-4-neon"]),
        json!(["-m", "gemini-4-neon"]),
    ] {
        let mut ctx = effort_ctx(provider.clone(), "max");
        ctx.adapter_options
            .insert("extraArgs".to_string(), extra.clone());
        assert_eq!(effort_args(&ctx), vec!["--effort", "xhigh"], "{extra}");
    }
    // 模型 id 自带别的档位：agy 报 conflicts，不传 --effort
    let mut ctx = effort_ctx(provider.clone(), "max");
    ctx.adapter_options.insert(
        "extraArgs".to_string(),
        json!(["--model", "gemini-4-neon-high"]),
    );
    assert!(effort_args(&ctx).is_empty());
    let mut ctx = effort_ctx(provider, "high");
    ctx.adapter_options.insert(
        "extraArgs".to_string(),
        json!(["-m", "gemini-pro-orchestrator"]),
    );
    assert!(effort_args(&ctx).is_empty());
}

#[test]
fn workspace_launch_adds_the_project_directory() {
    let mut ctx = context();
    ctx.workspace_path = Some("/ws".to_string());
    ctx.project_path = "/ws/app".to_string();

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(result.args, vec!["--add-dir", "/ws/app"]);
}

#[test]
fn workspace_launch_in_the_project_directory_adds_nothing() {
    let mut ctx = context();
    ctx.workspace_path = Some("/ws".to_string());
    ctx.project_path = "/ws".to_string();

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert!(result.args.is_empty());
}

#[test]
fn project_hooks_are_staged_per_session_through_add_dir() {
    let project = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let adapter = AntigravityAdapter::new();
    adapter
        .sync_project_hooks(
            project.path(),
            Some(std::path::Path::new("/opt/cc-panes-cli-hook")),
            &HashMap::new(),
        )
        .unwrap();
    let mut ctx = context();
    ctx.project_path = project.path().to_string_lossy().into_owned();
    ctx.data_dir = data.path().to_path_buf();
    ctx.adapter_options.insert(
        crate::HOOK_BINARY_OPTION.to_string(),
        json!("/opt/cc-panes-cli-hook"),
    );
    ctx.adapter_options.insert(
        crate::PROJECT_HOOKS_SYNC_OPTION.to_string(),
        json!("synced"),
    );

    let result = adapter.build_command_with_trust(&ctx, true).unwrap();

    let staging = data.path().join("skill-staging").join("session-1");
    assert_eq!(
        result.args,
        vec![
            "--add-dir".to_string(),
            staging.to_string_lossy().into_owned()
        ]
    );
    let staged: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(staging.join(".agents/hooks.json")).unwrap())
            .unwrap();
    assert!(staged["cc-panes-session-inject"]["SessionStart"].is_array());
    assert!(staged["cc-panes-state-turn-end"]["Stop"].is_array());
    // 项目里只有 CC-Panes 自己的缓存目录，不写 `.agents/`
    assert!(!project.path().join(".agents").exists());
}

fn all_hooks(enabled: bool) -> HashMap<String, bool> {
    crate::antigravity_hooks::project_hook_definitions()
        .into_iter()
        .map(|def| (def.name, enabled))
        .collect()
}

/// 审阅 #1：工作空间（启动目录）显式全关、项目自己全开 → 这次会话一个项目 hook 都不装，
/// 不能退回项目目录的旧缓存。
#[test]
fn workspace_all_off_does_not_fall_back_to_the_project_cache() {
    let workspace = tempfile::tempdir().unwrap();
    let project = workspace.path().join("app");
    std::fs::create_dir_all(&project).unwrap();
    let data = tempfile::tempdir().unwrap();
    let adapter = AntigravityAdapter::new();
    let binary = std::path::Path::new("/opt/cc-panes-cli-hook");
    adapter
        .sync_project_hooks(&project, Some(binary), &all_hooks(true))
        .unwrap();
    adapter
        .sync_project_hooks(workspace.path(), None, &all_hooks(false))
        .unwrap();
    let mut ctx = context();
    ctx.workspace_path = Some(workspace.path().to_string_lossy().into_owned());
    ctx.project_path = project.to_string_lossy().into_owned();
    ctx.data_dir = data.path().to_path_buf();
    ctx.adapter_options
        .insert(crate::HOOK_BINARY_OPTION.to_string(), json!(binary));

    let result = adapter.build_command_with_trust(&ctx, true).unwrap();

    let staging = data.path().join("skill-staging").join("session-1");
    assert!(
        !staging.join(".agents/hooks.json").exists(),
        "explicit all-off in the launch dir must win over the project cache"
    );
    assert_eq!(
        result.args,
        vec!["--add-dir".to_string(), ctx.project_path.clone()]
    );
}

/// 构建会话时登记启动目录（工作空间根），卸载清理能找到它。
#[test]
fn launch_dir_cache_is_recorded_for_uninstall() {
    let workspace = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let adapter = AntigravityAdapter::new();
    adapter
        .sync_project_hooks(workspace.path(), None, &all_hooks(false))
        .unwrap();
    let mut ctx = context();
    ctx.workspace_path = Some(workspace.path().to_string_lossy().into_owned());
    ctx.project_path = workspace.path().to_string_lossy().into_owned();
    ctx.data_dir = data.path().to_path_buf();

    adapter.build_command_with_trust(&ctx, true).unwrap();

    let (removed, _) = crate::antigravity_hooks::cleanup_recorded_hook_caches(data.path());
    assert_eq!(
        removed,
        vec![crate::antigravity_hooks::project_hooks_cache_path(
            workspace.path()
        )]
    );
}

/// 启动时同步失败 / 被启动档跳过：启动目录里的旧缓存不再生效。
#[test]
fn failed_or_skipped_launch_sync_does_not_read_a_stale_cache() {
    for outcome in ["failed", "skipped"] {
        let project = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let adapter = AntigravityAdapter::new();
        adapter
            .sync_project_hooks(project.path(), None, &all_hooks(true))
            .unwrap();
        let mut ctx = context();
        ctx.project_path = project.path().to_string_lossy().into_owned();
        ctx.data_dir = data.path().to_path_buf();
        ctx.adapter_options.insert(
            crate::HOOK_BINARY_OPTION.to_string(),
            json!("/opt/cc-panes-cli-hook"),
        );
        ctx.adapter_options
            .insert(crate::PROJECT_HOOKS_SYNC_OPTION.to_string(), json!(outcome));

        let result = adapter.build_command_with_trust(&ctx, true).unwrap();

        assert!(result.args.is_empty(), "{outcome}: {:?}", result.args);
    }
}

/// 缓存只存开关；hook 命令按本次启动的 cli-hook 路径现生成（升级 / 搬家后不会指向旧路径）。
#[test]
fn hook_commands_come_from_the_current_install_not_the_cache() {
    let project = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let adapter = AntigravityAdapter::new();
    adapter
        .sync_project_hooks(
            project.path(),
            Some(std::path::Path::new("/old/install/cc-panes-cli-hook")),
            &all_hooks(true),
        )
        .unwrap();
    let cache = std::fs::read_to_string(crate::antigravity_hooks::project_hooks_cache_path(
        project.path(),
    ))
    .unwrap();
    assert!(!cache.contains("/old/install"), "cache keeps toggles only");
    let mut ctx = context();
    ctx.project_path = project.path().to_string_lossy().into_owned();
    ctx.data_dir = data.path().to_path_buf();
    ctx.adapter_options.insert(
        crate::HOOK_BINARY_OPTION.to_string(),
        json!("/new/install/cc-panes-cli-hook"),
    );

    adapter.build_command_with_trust(&ctx, true).unwrap();

    let staged = std::fs::read_to_string(
        data.path()
            .join("skill-staging/session-1/.agents/hooks.json"),
    )
    .unwrap();
    assert!(staged.contains("/new/install/cc-panes-cli-hook"));
    assert!(!staged.contains("/old/install"));
}

#[test]
fn system_prompt_is_injected_by_a_session_start_hook_in_the_staging() {
    let data = tempfile::tempdir().unwrap();
    let mut ctx = context();
    ctx.data_dir = data.path().to_path_buf();
    ctx.append_system_prompt = Some("Follow the repository instructions".to_string());

    let result = AntigravityAdapter::new()
        .build_command_with_trust(&ctx, true)
        .unwrap();

    let staging = data.path().join("skill-staging").join("session-1");
    assert_eq!(
        result.args,
        vec![
            "--add-dir".to_string(),
            staging.to_string_lossy().into_owned()
        ]
    );
    let hooks: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(staging.join(".agents/hooks.json")).unwrap())
            .unwrap();
    assert!(
        hooks["cc-panes-system-prompt"]["SessionStart"][0]["command"]
            .as_str()
            .unwrap()
            .contains("system-prompt.json")
    );
    let output: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(staging.join(".ccpanes/system-prompt.json")).unwrap(),
    )
    .unwrap();
    let message = output["injectSteps"][0]["systemMessage"]["systemMessage"]
        .as_str()
        .unwrap();
    // 前言说明来源（CC-Panes 里用户配置的项目上下文），原文完整保留在后面
    assert!(message.starts_with(crate::antigravity_hooks::SYSTEM_PROMPT_PREFACE));
    assert!(message.ends_with("\n\nFollow the repository instructions"));
}

#[test]
fn verbose_sets_verbosity_high_through_session_settings() {
    let mut ctx = context();
    ctx.adapter_options
        .insert("verbose".to_string(), json!(true));

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(result.args, vec!["--settings", r#"{"verbosity":"high"}"#]);
}

/// 密钥账号 + 详细输出：只能有一个 `--settings`，两个键并在一起。
#[test]
fn verbose_merges_into_the_key_account_settings() {
    let mut ctx = context();
    ctx.provider = Some(gemini_provider(None));
    ctx.adapter_options
        .insert("verbose".to_string(), json!(true));

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(
        result
            .args
            .iter()
            .filter(|arg| *arg == "--settings")
            .count(),
        1
    );
    let settings: serde_json::Value = serde_json::from_str(&result.args[1]).unwrap();
    assert_eq!(
        settings,
        json!({"modelProvider": "gemini", "verbosity": "high"})
    );
}

#[test]
fn verbose_false_adds_nothing() {
    let mut ctx = context();
    ctx.adapter_options
        .insert("verbose".to_string(), json!(false));

    let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

    assert!(result.args.is_empty());
}

#[test]
fn capabilities_match_v1_integration_surface() {
    let adapter = AntigravityAdapter::new();
    let info = adapter.info();
    assert_eq!(info.id, "antigravity");
    assert_eq!(info.display_name, "Antigravity");
    assert_eq!(info.executable, "agy");
    assert_eq!(info.version_args, vec!["--version".to_string()]);

    let caps = adapter.capabilities();
    assert!(caps.supports_yolo);
    assert!(caps.supports_provider);
    assert!(caps.supports_resume);
    // 全局 `~/.gemini/config/mcp_config.json` 注入
    assert!(caps.supports_mcp);
    assert!(caps.supports_system_prompt);
    assert!(caps.supports_workspace);
    assert!(caps.supports_project_hooks);
    assert!(!caps.supports_issued_session_id);
    assert!(!caps.supports_rpc);
    assert!(!caps.supports_structured_result);
    assert!(caps.supports_orchestrated_launch);
    assert!(adapter.requires_launch_arg_prompt());
    assert!(caps.supports_effort_option);
    assert!(caps.supports_verbose_option);
    assert!(!caps.supports_max_turns_option);
    assert_eq!(caps.compatible_provider_types, vec!["gemini".to_string()]);
    // 拿到了 ccpanes MCP（全局文件 + ctl 代理），可以回报结果
    assert!(adapter.can_report_task_result());
    assert!(adapter.global_skills_dir().is_none());
}

/// 目录没被 agy 信任时不能挂 staging：确认后的第一轮会把项目文件写进去（docs/122）。
#[test]
fn staging_is_only_mounted_once_agy_trusts_the_launch_folder() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let nested = project.join("nested");
    let settings = root.path().join("gemini/antigravity-cli/settings.json");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let mut ctx = context();
    ctx.data_dir = root.path().join("data");
    ctx.append_system_prompt = Some("Follow the repository instructions".to_string());
    ctx.provider = Some(gemini_provider(root.path().join("gemini").to_str()));
    let mounts = |ctx: &CliAdapterContext| {
        let result = AntigravityAdapter::new().build_command(ctx).unwrap();
        result.args.iter().any(|arg| arg == "--add-dir")
    };

    ctx.project_path = project.to_string_lossy().into_owned();
    assert!(!mounts(&ctx), "no settings file yet");
    assert!(!ctx.data_dir.join("skill-staging").exists());

    let trusted = json!({ "trustedWorkspaces": [project.to_string_lossy()] });
    std::fs::write(&settings, trusted.to_string()).unwrap();
    assert!(mounts(&ctx));

    // 信任不继承给子目录
    ctx.project_path = nested.to_string_lossy().into_owned();
    assert!(!mounts(&ctx));

    // 读不出设置：保持原有的挂载行为
    std::fs::write(&settings, "{").unwrap();
    assert!(mounts(&ctx));
}
