use super::*;
use crate::CliToolAdapter;
use tempfile::tempdir;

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
fn user_commands_in_our_group_are_kept() {
    let user = serde_json::json!({"type": "command", "command": "my-notify"});
    let ours = serde_json::json!({"type": "command", "command": "'/x/cc-panes-cli-hook' turn-end"});
    let mut entries = vec![
        serde_json::json!({"hooks": [ours.clone(), user.clone()]}),
        serde_json::json!({"hooks": [ours]}),
    ];
    assert!(CodexAdapter::remove_ccpanes_hooks(&mut entries));
    assert_eq!(entries, [serde_json::json!({"hooks": [user]})]);
    assert!(!CodexAdapter::remove_ccpanes_hooks(&mut entries));
}
