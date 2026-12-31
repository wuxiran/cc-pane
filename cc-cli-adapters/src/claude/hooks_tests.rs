use super::*;
use crate::{CcPaneEvent, CliToolAdapter};
use std::collections::HashMap;
use tempfile::tempdir;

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
    // Unix 带存在性守卫；Windows 上没有哪种条件语法能过所有 shell
    if cfg!(windows) {
        assert!(!content.contains("if exist"));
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
    assert_eq!(
        settings["hooks"]["PreToolUse"][0]["hooks"][0]["async"],
        false
    );
    let hook = &settings["hooks"]["PermissionRequest"][0]["hooks"][0];
    assert_eq!(hook["async"], false);
    // 临时目录带 `~` 等字符时（Windows CI 的 `RUNNER~1`）子命令在 `args` 里
    assert!(crate::hook_command::hook_entry_command(hook)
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
        assert!(!content.contains("if exist"));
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

/// 同一个项目先后被旧版本、路径带空格的安装、WSL 会话写过：每个事件只留最新的一条。
#[test]
fn every_command_form_is_recognised_and_replaced() {
    let dir = tempdir().unwrap();
    let settings_path = dir.path().join(".claude/settings.local.json");
    fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
    let old = r#"if exist "C:\x\cc-panes-cli-hook.exe" "C:\x\cc-panes-cli-hook.exe" turn-end"#;
    fs::write(
        &settings_path,
        serde_json::json!({"hooks": {"Stop": [
            {"matcher": "", "hooks": [{"type": "command", "command": old}]}
        ]}})
        .to_string(),
    )
    .unwrap();
    let adapter = ClaudeAdapter::new();
    assert!(adapter
        .project_hooks_need_command_upgrade(dir.path())
        .unwrap());
    for binary in [
        "C:/Program Files/cc-panes/cc-panes-cli-hook.exe",
        "D:/cc-panes/cc-panes-cli-hook.exe",
        "/mnt/d/cc-panes/cc-panes-cli-hook.exe",
        "C:/Program Files/cc-panes/cc-panes-cli-hook.exe",
    ] {
        adapter
            .sync_project_hooks(dir.path(), Some(Path::new(binary)), &HashMap::new())
            .unwrap();
        let settings = ClaudeAdapter::read_settings(&settings_path).unwrap();
        let stop = settings["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 1, "{binary}: {stop:?}");
        assert!(stop[0].to_string().contains(binary), "{stop:?}");
        let on_failure = stop[0]["hooks"][0].get("onFailure");
        assert_eq!(on_failure.is_some(), !binary.starts_with('/'), "{stop:?}");
        let statuses = adapter.get_project_hook_statuses(dir.path()).unwrap();
        assert!(statuses.iter().all(|status| status.enabled), "{binary}");
    }
    let settings = ClaudeAdapter::read_settings(&settings_path).unwrap();
    assert_eq!(
        settings["hooks"]["Stop"][0]["hooks"][0]["args"][0],
        "turn-end"
    );
    adapter.cleanup_project_hooks(dir.path()).unwrap();
    let settings = ClaudeAdapter::read_settings(&settings_path).unwrap();
    assert!(!settings.to_string().contains("cc-panes-cli-hook"));
}

/// 用户把自己的命令加进了 CC-Panes 生成的那一组：升级、关闭、卸载都不能带走它。
#[test]
fn user_commands_in_our_group_survive_upgrade_disable_and_cleanup() {
    let dir = tempdir().unwrap();
    let settings_path = dir.path().join(".claude/settings.local.json");
    fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
    let old = r#"if exist "C:\x\cc-panes-cli-hook.exe" "C:\x\cc-panes-cli-hook.exe" turn-end"#;
    let mixed = serde_json::json!({"hooks": {"Stop": [{"matcher": "", "hooks": [
        {"type": "command", "command": old},
        {"type": "command", "command": "my-notify", "timeout": 3}
    ]}]}});
    let adapter = ClaudeAdapter::new();
    let binary = Path::new("D:/cc-panes/cc-panes-cli-hook.exe");
    let off = HOOK_DEFS
        .iter()
        .map(|def| (def.name.to_string(), false))
        .collect::<HashMap<_, _>>();
    let user_group = serde_json::json!({"matcher": "", "hooks": [
        {"type": "command", "command": "my-notify", "timeout": 3}
    ]});
    let reset = || fs::write(&settings_path, mixed.to_string()).unwrap();
    let stop = || ClaudeAdapter::read_settings(&settings_path).unwrap()["hooks"]["Stop"].clone();

    reset();
    adapter
        .sync_project_hooks(dir.path(), Some(binary), &HashMap::new())
        .unwrap();
    assert_eq!(stop()[0], user_group);
    assert_eq!(stop().as_array().unwrap().len(), 2);
    assert!(!stop().to_string().contains("if exist"));

    reset();
    adapter.sync_project_hooks(dir.path(), None, &off).unwrap();
    assert_eq!(stop(), serde_json::json!([user_group.clone()]));

    reset();
    adapter.cleanup_project_hooks(dir.path()).unwrap();
    assert_eq!(stop(), serde_json::json!([user_group]));
}
