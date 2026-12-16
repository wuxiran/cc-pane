use super::*;
use crate::CliProvider;

fn fresh_data_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ccpanes_oc_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn ctx(data_dir: std::path::PathBuf) -> CliAdapterContext {
    let project_path = data_dir.join("project");
    std::fs::create_dir_all(&project_path).unwrap();
    CliAdapterContext {
        session_id: "sess-1".to_string(),
        project_path: project_path.to_string_lossy().into_owned(),
        workspace_path: None,
        provider: None,
        executable_override: None,
        adapter_options: Default::default(),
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
        data_dir,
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

fn read_config(path: &str) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn write_config(path: &Path, config: serde_json::Value) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
}

#[test]
fn managed_config_write_failure_aborts_launch_instead_of_using_native_config() {
    let dir = fresh_data_dir("managed_write_failure");
    let mut context = ctx(dir.clone());
    let blocked_data_dir = dir.join("not-a-directory");
    std::fs::write(&blocked_data_dir, "blocked").unwrap();
    context.data_dir = blocked_data_dir;
    context.provider = Some(CliProvider {
        id: "managed".to_string(),
        name: "Managed".to_string(),
        provider_type: "opencode".to_string(),
        api_key: Some("test-secret".to_string()),
        base_url: Some("https://example.test/v1".to_string()),
        region: None,
        project_id: None,
        aws_profile: None,
        config_dir: None,
        codex_wire_api: None,
        is_default: false,
        disable_telemetry: false,
    });

    let result = OpenCodeAdapter::new().build_command_with_config_sources(
        &context,
        Some(OsStr::new("existing-tui-config")),
        None,
        None,
        None,
    );
    let error = match result {
        Err(error) => error,
        Ok(_) => panic!("managed config failure must abort the launch"),
    };

    assert!(error
        .to_string()
        .contains("Managed OpenCode session configuration could not be written"));
    assert!(!error.to_string().contains("test-secret"));
}

fn project_theme_path(ctx: &CliAdapterContext) -> PathBuf {
    Path::new(
        ctx.workspace_path
            .as_deref()
            .unwrap_or(ctx.project_path.as_str()),
    )
    .join(".opencode/themes/ccpanes.json")
}

#[test]
fn tui_config_defaults_to_ccpanes_theme() {
    let c = ctx(fresh_data_dir("tui_default"));

    let path = OpenCodeAdapter::new()
        .write_session_tui_config(&c, None, None, None, None)
        .unwrap()
        .expect("tui config should be written");
    let cfg = read_config(&path);

    assert_eq!(cfg["$schema"], "https://opencode.ai/tui.json");
    assert_eq!(cfg["theme"], "ccpanes");
    assert!(path.ends_with("ccpanes-tui.json"));
    assert!(!c
        .data_dir
        .join("cli-adapters/opencode/sess-1/tui.json")
        .exists());
}

#[test]
fn tui_config_preserves_user_theme_and_settings() {
    let data_dir = fresh_data_dir("tui_user_theme");
    let user_config = data_dir.join("user-tui.json");
    write_config(
        &user_config,
        serde_json::json!({
            "theme": "catppuccin",
            "mouse": false
        }),
    );
    let c = ctx(data_dir);

    let path = OpenCodeAdapter::new()
        .write_session_tui_config(&c, None, Some(&user_config), None, None)
        .unwrap()
        .expect("tui config should be written");
    let cfg = read_config(&path);

    assert_eq!(cfg["theme"], "catppuccin");
    assert_eq!(cfg["mouse"], false);
    assert!(!project_theme_path(&c).exists());
}

#[test]
fn tui_config_adds_ccpanes_theme_to_user_settings_without_theme() {
    let data_dir = fresh_data_dir("tui_user_settings");
    let user_config = data_dir.join("user-tui.json");
    write_config(
        &user_config,
        serde_json::json!({
            "scroll_speed": 2,
            "diff_style": "stacked"
        }),
    );
    let c = ctx(data_dir);

    let path = OpenCodeAdapter::new()
        .write_session_tui_config(&c, None, Some(&user_config), None, None)
        .unwrap()
        .expect("tui config should be written");
    let cfg = read_config(&path);

    assert_eq!(cfg["theme"], "ccpanes");
    assert_eq!(cfg["scroll_speed"], 2);
    assert_eq!(cfg["diff_style"], "stacked");
}

#[test]
fn tui_config_skips_injection_when_user_config_cannot_be_merged() {
    let data_dir = fresh_data_dir("tui_invalid_user_config");
    let user_config = data_dir.join("user-tui.json");
    std::fs::write(&user_config, "{ invalid json").unwrap();
    let c = ctx(data_dir.clone());

    let path = OpenCodeAdapter::new()
        .write_session_tui_config(&c, None, Some(&user_config), None, None)
        .unwrap();

    assert!(path.is_none());
    assert!(!data_dir
        .join("cli-adapters/opencode/sess-1/ccpanes-tui.json")
        .exists());
}

#[test]
fn tui_config_preserves_legacy_user_theme_from_main_config() {
    let data_dir = fresh_data_dir("legacy_user_theme");
    let user_tui_config = data_dir.join("user-tui.json");
    let user_main_config = data_dir.join("user-opencode.json");
    write_config(&user_tui_config, serde_json::json!({ "mouse": false }));
    write_config(&user_main_config, serde_json::json!({ "theme": "dracula" }));
    let c = ctx(data_dir);

    let path = OpenCodeAdapter::new()
        .write_session_tui_config(
            &c,
            None,
            Some(&user_tui_config),
            Some(&user_main_config),
            None,
        )
        .unwrap()
        .expect("tui config should be written");
    let cfg = read_config(&path);

    assert_eq!(cfg["theme"], "dracula");
    assert_eq!(cfg["mouse"], false);
    assert!(!project_theme_path(&c).exists());
}

#[test]
fn main_config_injects_ccpanes_theme_for_legacy_versions() {
    let c = ctx(fresh_data_dir("legacy_main_theme"));
    let theme = serde_json::json!("ccpanes");

    let path = OpenCodeAdapter::new()
        .write_session_config(&c, Some(&theme))
        .unwrap()
        .expect("main config should be written");
    let cfg = read_config(&path);

    assert_eq!(cfg["theme"], "ccpanes");
}

#[test]
fn session_configs_inject_same_theme_through_both_channels() {
    let mut c = ctx(fresh_data_dir("dual_theme_channels"));
    c.skip_mcp = true;

    let env = OpenCodeAdapter::new()
        .write_session_configs(&c, None, None, None, None)
        .unwrap();
    let main_path = env
        .get("OPENCODE_CONFIG")
        .expect("legacy main config should be injected");
    let tui_path = env
        .get("OPENCODE_TUI_CONFIG")
        .expect("dedicated tui config should be injected");

    assert_eq!(read_config(main_path)["theme"], "ccpanes");
    assert_eq!(read_config(tui_path)["theme"], "ccpanes");
    let theme = read_config(project_theme_path(&c).to_str().unwrap());
    assert_eq!(theme["$schema"], "https://opencode.ai/theme.json");
    assert_eq!(theme["theme"]["background"], "transparent");
    assert_eq!(theme["theme"].as_object().unwrap().len(), 50);
    assert!(tui_path.ends_with("ccpanes-tui.json"));
    assert!(!std::path::Path::new(main_path)
        .with_file_name("tui.json")
        .exists());
}

#[test]
fn session_configs_write_theme_to_workspace_launch_root() {
    let data_dir = fresh_data_dir("workspace_theme_root");
    let mut c = ctx(data_dir.clone());
    c.skip_mcp = true;
    let workspace_path = data_dir.join("workspace");
    std::fs::create_dir_all(&workspace_path).unwrap();
    c.workspace_path = Some(workspace_path.to_string_lossy().into_owned());
    let original_project_theme_path =
        Path::new(&c.project_path).join(".opencode/themes/ccpanes.json");

    OpenCodeAdapter::new()
        .write_session_configs(&c, None, None, None, None)
        .unwrap();

    assert!(project_theme_path(&c).is_file());
    assert!(!original_project_theme_path.exists());
}

#[test]
fn ccpanes_theme_is_mode_independent_and_transparent() {
    let config: serde_json::Value = serde_json::from_str(CCPANES_THEME_JSON).unwrap();
    let theme = config["theme"].as_object().unwrap();

    assert_eq!(theme.len(), 50);
    for (name, value) in theme {
        assert!(
            value.is_string(),
            "theme color {name} must not depend on dark/light mode: {value}"
        );
    }
    assert_eq!(theme["background"], "transparent");
    assert_eq!(theme["backgroundPanel"], "transparent");
    assert_eq!(theme["backgroundElement"], "transparent");
    assert!(theme.get("backgroundMenu").is_none());
    assert_eq!(theme["diffAddedBg"], "#20303b");
    assert_eq!(theme["diffRemovedBg"], "#37222c");
    assert_eq!(theme["diffContextBg"], "#141414");
    assert_eq!(theme["diffAddedLineNumberBg"], "#1b2b34");
    assert_eq!(theme["diffRemovedLineNumberBg"], "#2d1f26");
    assert_eq!(theme["text"], "#eeeeee");
    assert_eq!(theme["primary"], "#fab283");
    assert!(!CCPANES_THEME_JSON.contains("lightStep"));
}

#[test]
fn build_command_injects_native_absolute_session_config_paths() {
    let mut c = ctx(fresh_data_dir("build_command_session_paths"));
    c.executable_override = Some("opencode-test-executable".to_string());
    c.skip_mcp = true;

    let cmd = OpenCodeAdapter::new()
        .build_command_with_config_sources(&c, None, None, None, None)
        .unwrap();

    for key in ["OPENCODE_CONFIG", "OPENCODE_TUI_CONFIG"] {
        let path = Path::new(cmd.env_inject.get(key).unwrap());
        assert!(path.is_absolute(), "{key} must use a native absolute path");
        assert!(path.is_file(), "{key} must reference an existing file");
        assert!(path.starts_with(OpenCodeAdapter::adapter_root(&c)));
    }
    assert!(read_config(cmd.env_inject.get("OPENCODE_CONFIG").unwrap())
        .get("permission")
        .is_none());
    assert!(project_theme_path(&c).is_file());
}

#[test]
fn yolo_mode_injects_allow_permission_into_session_config() {
    let mut c = ctx(fresh_data_dir("yolo_permission"));
    c.executable_override = Some("opencode-test-executable".to_string());
    c.skip_mcp = true;
    c.yolo_mode = true;

    let cmd = OpenCodeAdapter::new()
        .build_command_with_config_sources(&c, None, None, None, None)
        .unwrap();

    let config_path = cmd
        .env_inject
        .get("OPENCODE_CONFIG")
        .expect("YOLO mode must inject a per-session OpenCode config");
    let config = read_config(config_path);
    assert_eq!(
        config.get("permission").and_then(serde_json::Value::as_str),
        Some("allow")
    );
}

#[test]
fn session_configs_skip_both_theme_channels_for_custom_tui_env() {
    let mut c = ctx(fresh_data_dir("custom_tui_channels"));
    c.skip_mcp = true;
    c.append_system_prompt = Some("keep non-theme config".to_string());

    let env = OpenCodeAdapter::new()
        .write_session_configs(
            &c,
            Some(std::ffi::OsStr::new("/custom/opencode/tui.json")),
            None,
            None,
            None,
        )
        .unwrap();

    let main_path = env
        .get("OPENCODE_CONFIG")
        .expect("non-theme main config should still be injected");
    assert!(read_config(main_path).get("theme").is_none());
    assert!(!env.contains_key("OPENCODE_TUI_CONFIG"));
    assert!(!project_theme_path(&c).exists());
}

#[test]
fn session_configs_clear_owned_legacy_migration_files_on_relaunch() {
    let mut c = ctx(fresh_data_dir("legacy_migration_relaunch"));
    c.skip_mcp = true;
    let adapter = OpenCodeAdapter::new();
    let first = adapter
        .write_session_configs(&c, None, None, None, None)
        .unwrap();
    let main_path = std::path::PathBuf::from(first.get("OPENCODE_CONFIG").unwrap());
    let migrated_tui = main_path.with_file_name("tui.json");
    let migration_backup =
        std::path::PathBuf::from(format!("{}.tui-migration.bak", main_path.to_string_lossy()));
    std::fs::write(&migrated_tui, r#"{"theme":"ccpanes"}"#).unwrap();
    std::fs::write(&migration_backup, r#"{"theme":"ccpanes"}"#).unwrap();

    let second = adapter
        .write_session_configs(&c, None, None, None, None)
        .unwrap();

    assert!(!migrated_tui.exists());
    assert!(!migration_backup.exists());
    assert_eq!(
        read_config(second.get("OPENCODE_CONFIG").unwrap())["theme"],
        "ccpanes"
    );
}

#[test]
fn session_configs_respect_workspace_theme_without_writing_ccpanes_theme() {
    let data_dir = fresh_data_dir("workspace_theme");
    let mut c = ctx(data_dir.clone());
    c.skip_mcp = true;
    let workspace_path = data_dir.join("workspace");
    std::fs::create_dir_all(&workspace_path).unwrap();
    c.workspace_path = Some(workspace_path.to_string_lossy().into_owned());
    write_config(
        &workspace_path.join(".opencode/tui.json"),
        serde_json::json!({ "theme": "dracula" }),
    );

    let env = OpenCodeAdapter::new()
        .write_session_configs(&c, None, None, None, None)
        .unwrap();

    assert!(!project_theme_path(&c).exists());
    let main = read_config(env.get("OPENCODE_CONFIG").unwrap());
    let tui = read_config(env.get("OPENCODE_TUI_CONFIG").unwrap());
    assert_eq!(main["theme"], "dracula");
    assert_eq!(tui["theme"], "dracula");
}

#[test]
fn session_configs_promote_legacy_project_theme_without_writing_ccpanes_theme() {
    let mut c = ctx(fresh_data_dir("legacy_project_theme"));
    c.skip_mcp = true;
    write_config(
        &Path::new(&c.project_path).join(".opencode/opencode.json"),
        serde_json::json!({ "theme": "gruvbox" }),
    );

    let env = OpenCodeAdapter::new()
        .write_session_configs(&c, None, None, None, None)
        .unwrap();

    assert!(!project_theme_path(&c).exists());
    assert_eq!(
        read_config(env.get("OPENCODE_CONFIG").unwrap())["theme"],
        "gruvbox"
    );
    assert_eq!(
        read_config(env.get("OPENCODE_TUI_CONFIG").unwrap())["theme"],
        "gruvbox"
    );
}

#[test]
fn session_configs_migrate_owned_none_background_theme() {
    let data_dir = fresh_data_dir("legacy_none_background_theme");
    let mut c = ctx(data_dir.clone());
    c.skip_mcp = true;
    let workspace_path = data_dir.join("workspace");
    std::fs::create_dir_all(&workspace_path).unwrap();
    c.workspace_path = Some(workspace_path.to_string_lossy().into_owned());
    let theme_path = project_theme_path(&c);
    let mut legacy: serde_json::Value = serde_json::from_str(CCPANES_THEME_JSON).unwrap();
    let colors = legacy["theme"].as_object_mut().unwrap();
    for key in ["background", "backgroundPanel", "backgroundElement"] {
        colors.insert(key.to_string(), serde_json::json!("none"));
    }
    write_config(&theme_path, legacy);

    let env = OpenCodeAdapter::new()
        .write_session_configs(&c, None, None, None, None)
        .unwrap();

    let migrated = read_config(theme_path.to_str().unwrap());
    assert_eq!(migrated["theme"]["background"], "transparent");
    assert_eq!(migrated["theme"]["backgroundPanel"], "transparent");
    assert_eq!(migrated["theme"]["backgroundElement"], "transparent");
    assert_eq!(
        read_config(env.get("OPENCODE_TUI_CONFIG").unwrap())["theme"],
        "ccpanes"
    );
}

#[test]
fn session_configs_do_not_overwrite_conflicting_project_theme_file() {
    let mut c = ctx(fresh_data_dir("theme_conflict"));
    c.skip_mcp = true;
    c.append_system_prompt = Some("keep non-theme config".to_string());
    let theme_path = project_theme_path(&c);
    write_config(
        &theme_path,
        serde_json::json!({
            "$schema": "https://opencode.ai/theme.json",
            "theme": { "background": "#123456" }
        }),
    );

    let env = OpenCodeAdapter::new()
        .write_session_configs(&c, None, None, None, None)
        .unwrap();

    assert_eq!(
        read_config(theme_path.to_str().unwrap())["theme"]["background"],
        "#123456"
    );
    assert!(!env.contains_key("OPENCODE_TUI_CONFIG"));
    assert!(read_config(env.get("OPENCODE_CONFIG").unwrap())
        .get("theme")
        .is_none());
}

#[test]
fn session_configs_do_not_shadow_user_global_ccpanes_theme() {
    let mut c = ctx(fresh_data_dir("global_theme_conflict"));
    c.skip_mcp = true;
    c.append_system_prompt = Some("keep non-theme config".to_string());
    let user_theme = c.data_dir.join("user/themes/ccpanes.json");
    write_config(
        &user_theme,
        serde_json::json!({
            "$schema": "https://opencode.ai/theme.json",
            "theme": { "background": "#654321" }
        }),
    );

    let env = OpenCodeAdapter::new()
        .write_session_configs(&c, None, None, None, Some(&user_theme))
        .unwrap();

    assert!(!project_theme_path(&c).exists());
    assert_eq!(
        read_config(user_theme.to_str().unwrap())["theme"]["background"],
        "#654321"
    );
    assert!(!env.contains_key("OPENCODE_TUI_CONFIG"));
    assert!(read_config(env.get("OPENCODE_CONFIG").unwrap())
        .get("theme")
        .is_none());
}

#[test]
fn config_injects_orchestrator_mcp_with_bearer() {
    let mut c = ctx(fresh_data_dir("mcp"));
    c.orchestrator_port = Some(8123);
    c.orchestrator_token = Some("tok-xyz".to_string());
    c.launch_id = Some("launch-9".to_string());

    let path = OpenCodeAdapter::new()
        .write_session_config(&c, None)
        .unwrap()
        .expect("config should be written");
    let cfg = read_config(&path);
    let ccpanes = &cfg["mcp"]["ccpanes"];
    assert_eq!(ccpanes["type"], "remote");
    assert_eq!(ccpanes["enabled"], true);
    assert_eq!(ccpanes["headers"]["Authorization"], "Bearer tok-xyz");
    let url = ccpanes["url"].as_str().unwrap();
    assert!(url.contains("127.0.0.1:8123/mcp?token=tok-xyz"));
    assert!(url.contains("launchId=launch-9"));
}

#[test]
fn config_skips_mcp_when_skip_mcp_set() {
    let mut c = ctx(fresh_data_dir("skip"));
    c.skip_mcp = true;
    c.orchestrator_port = Some(8123);
    c.orchestrator_token = Some("tok".to_string());
    // 仅 MCP 可注入但被 skip → 无内容 → None
    assert!(OpenCodeAdapter::new()
        .write_session_config(&c, None)
        .unwrap()
        .is_none());
}

/// docs/110 批 3：隔离时项目里没被选中的 server 经 `OPENCODE_CONFIG_CONTENT` 禁用，
/// 我们自己注入的与启动档允许的不动；不隔离时不注入该变量。
#[test]
fn isolation_disables_unselected_project_servers_via_config_content() {
    let mut c = ctx(fresh_data_dir("isolation"));
    c.executable_override = Some("/test-bin/opencode".to_string());
    let project = std::path::PathBuf::from(&c.project_path);
    std::fs::create_dir_all(project.join(".git")).unwrap();
    write_config(
        &project.join("opencode.json"),
        serde_json::json!({ "mcp": {
            "proj-only": { "type": "local", "command": ["proj-only-cmd"], "enabled": true },
            "picked": { "type": "local", "command": ["picked-cmd"] },
            "shared-a": { "type": "local", "command": ["shadowed"] }
        }}),
    );
    c.shared_mcp_urls
        .insert("shared-a".to_string(), "http://127.0.0.1:9/mcp".to_string());
    let adapter = OpenCodeAdapter::new();
    let build = |c: &CliAdapterContext| {
        adapter
            .build_command_with_config_sources(c, None, None, None, None)
            .unwrap()
            .env_inject
    };
    assert!(!build(&c).contains_key("OPENCODE_CONFIG_CONTENT"));

    c.disable_unlisted_mcp_servers = true;
    c.allowed_mcp_server_ids = vec!["picked".to_string(), "shared-a".to_string()];
    let env = build(&c);
    let content: serde_json::Value = serde_json::from_str(&env["OPENCODE_CONFIG_CONTENT"]).unwrap();
    assert_eq!(content["mcp"]["proj-only"]["enabled"], false);
    assert!(content["mcp"].get("picked").is_none());
    assert!(content["mcp"].get("shared-a").is_none());
    assert!(!env["OPENCODE_CONFIG_CONTENT"].contains("proj-only-cmd"));
}

#[test]
fn config_writes_instructions_file() {
    let mut c = ctx(fresh_data_dir("instr"));
    c.append_system_prompt = Some("you are a worker".to_string());

    let path = OpenCodeAdapter::new()
        .write_session_config(&c, None)
        .unwrap()
        .unwrap();
    let cfg = read_config(&path);
    let instr_path = cfg["instructions"][0].as_str().unwrap();
    assert_eq!(
        std::fs::read_to_string(instr_path).unwrap(),
        "you are a worker"
    );
}

#[test]
fn config_injects_provider_credentials() {
    let mut c = ctx(fresh_data_dir("prov"));
    c.provider = Some(CliProvider {
        id: "p1".to_string(),
        name: "My OpenAI".to_string(),
        provider_type: "open_ai".to_string(),
        api_key: Some("sk-abc".to_string()),
        base_url: Some("https://proxy.example/v1".to_string()),
        ..Default::default()
    });

    let path = OpenCodeAdapter::new()
        .write_session_config(&c, None)
        .unwrap()
        .unwrap();
    let cfg = read_config(&path);
    let opts = &cfg["provider"]["openai"]["options"];
    assert_eq!(opts["apiKey"], "sk-abc");
    assert_eq!(opts["baseURL"], "https://proxy.example/v1");
}

#[test]
fn sync_project_hooks_installs_and_removes_plugin() {
    let dir = fresh_data_dir("hooks");
    let adapter = OpenCodeAdapter::new();
    let plugin = OpenCodeAdapter::plugin_path(&dir);

    // 默认/启用 → 写入插件
    adapter
        .sync_project_hooks(&dir, None, &HashMap::new())
        .unwrap();
    assert!(plugin.is_file());
    assert!(std::fs::read_to_string(&plugin)
        .unwrap()
        .contains("ccpanes"));

    let statuses = adapter.get_project_hook_statuses(&dir).unwrap();
    assert_eq!(statuses[0].name, "ccpanes-plugin");
    assert!(statuses[0].enabled && statuses[0].supported);

    // 关闭 → 移除插件
    adapter
        .sync_project_hooks(
            &dir,
            None,
            &HashMap::from([("ccpanes-plugin".to_string(), false)]),
        )
        .unwrap();
    assert!(!plugin.is_file());
    assert!(!adapter.get_project_hook_statuses(&dir).unwrap()[0].enabled);
}

#[test]
fn sync_project_hooks_does_not_overwrite_or_remove_user_plugin() {
    let dir = fresh_data_dir("user-owned-hook");
    let adapter = OpenCodeAdapter::new();
    let plugin = OpenCodeAdapter::plugin_path(&dir);
    std::fs::create_dir_all(plugin.parent().unwrap()).unwrap();
    std::fs::write(&plugin, "export default { user: true };\n").unwrap();

    adapter
        .sync_project_hooks(&dir, None, &HashMap::new())
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&plugin).unwrap(),
        "export default { user: true };\n"
    );
    assert!(!adapter.get_project_hook_statuses(&dir).unwrap()[0].enabled);

    adapter
        .sync_project_hooks(
            &dir,
            None,
            &HashMap::from([("ccpanes-plugin".to_string(), false)]),
        )
        .unwrap();
    assert!(plugin.is_file());
}

#[test]
fn session_config_writes_are_isolated_and_replaced_atomically() {
    let dir = fresh_data_dir("atomic-config");
    let adapter = OpenCodeAdapter::new();
    let first = ctx(dir.clone());
    let mut second = ctx(dir);
    second.session_id = "sess-2".to_string();
    let first_path = adapter
        .write_session_config(&first, Some(&serde_json::json!("ccpanes")))
        .unwrap()
        .unwrap();
    let second_path = adapter
        .write_session_config(&second, Some(&serde_json::json!("ccpanes")))
        .unwrap()
        .unwrap();
    assert_ne!(first_path, second_path);
    assert!(Path::new(&first_path).is_file());
    assert!(Path::new(&second_path).is_file());
}

#[test]
fn build_command_passes_initial_prompt_via_prompt_flag() {
    let mut c = ctx(fresh_data_dir("prompt"));
    // override 跳过可执行解析，测试不依赖本机安装 opencode
    c.executable_override = Some("/usr/bin/opencode".to_string());
    c.skip_mcp = true;
    c.initial_prompt = Some("fix the login bug".to_string());

    let cmd = OpenCodeAdapter::new().build_command(&c).unwrap();
    // prompt 必须走 --prompt flag，不能作为 [project] 位置参数
    assert_eq!(
        cmd.args,
        vec!["--prompt".to_string(), "fix the login bug".to_string()]
    );
}

#[test]
fn build_command_keeps_full_tui() {
    let mut c = ctx(fresh_data_dir("transparent_terminal"));
    c.executable_override = Some("/usr/bin/opencode".to_string());

    let cmd = OpenCodeAdapter::new().build_command(&c).unwrap();

    assert!(!cmd.args.iter().any(|arg| arg == "--mini"));
    assert!(!cmd.args.iter().any(|arg| arg == "--minimal"));
}

#[test]
fn build_command_qualifies_selected_model_and_places_it_before_resume() {
    let mut c = ctx(fresh_data_dir("model"));
    c.executable_override = Some("/usr/bin/opencode".to_string());
    c.provider = Some(CliProvider {
        id: "openai-provider".to_string(),
        name: "OpenAI Provider".to_string(),
        provider_type: "open_ai".to_string(),
        ..Default::default()
    });
    c.adapter_options
        .insert("__ccpanesModelId".to_string(), serde_json::json!("gpt-5.4"));
    c.resume_id = Some("oc-session-42".to_string());
    c.initial_prompt = Some("continue".to_string());

    let result = OpenCodeAdapter::new()
        .build_command_with_config_sources(&c, None, None, None, None)
        .unwrap();

    assert_eq!(
        result.args,
        vec![
            "--model",
            "openai/gpt-5.4",
            "--session",
            "oc-session-42",
            "--prompt",
            "continue",
        ]
    );
}

#[test]
fn build_command_does_not_double_prefix_qualified_model() {
    let mut c = ctx(fresh_data_dir("qualified_model"));
    c.executable_override = Some("/usr/bin/opencode".to_string());
    c.provider = Some(CliProvider {
        id: "anthropic-provider".to_string(),
        name: "Anthropic Provider".to_string(),
        provider_type: "anthropic".to_string(),
        ..Default::default()
    });
    c.adapter_options.insert(
        "__ccpanesModelId".to_string(),
        serde_json::json!("custom/claude-sonnet-4-6"),
    );

    let result = OpenCodeAdapter::new()
        .build_command_with_config_sources(&c, None, None, None, None)
        .unwrap();

    assert_eq!(result.args, vec!["--model", "custom/claude-sonnet-4-6"]);
}

#[test]
fn build_command_appends_resume_session() {
    let mut c = ctx(fresh_data_dir("resume"));
    c.resume_id = Some("oc-session-42".to_string());
    // resolve_launch 会解析 opencode 可执行；本机未必装 → 直接验证 args 构造逻辑
    // 通过 build_command 的前半段不可单独取，故改为断言 resume flag 拼接：
    let result = OpenCodeAdapter::new().build_command(&c);
    if let Ok(cmd) = result {
        let joined = cmd.args.join(" ");
        assert!(joined.contains("--session oc-session-42"));
    }
    // 若 opencode 未安装，resolve_launch 报错，跳过断言（CI 环境无 opencode）。
}
