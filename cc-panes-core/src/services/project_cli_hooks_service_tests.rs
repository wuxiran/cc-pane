use super::*;
use cc_cli_adapters::{ClaudeAdapter, CodexAdapter};
use tempfile::tempdir;

fn build_registry() -> Arc<CliToolRegistry> {
    let mut registry = CliToolRegistry::new();
    registry.register(Arc::new(ClaudeAdapter::new()));
    registry.register(Arc::new(CodexAdapter::new()));
    Arc::new(registry)
}

#[test]
fn launch_hooks_use_cwd_but_keep_workspace_preferences() {
    let dir = tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let cwd = dir.path().join("unrelated-worktree");
    fs::create_dir_all(&cwd).unwrap();
    let binary = dir.path().join("cc-panes-cli-hook");
    fs::write(&binary, "fixture").unwrap();
    let state = StoredProjectCliHooks {
        tools: HashMap::from([(
            "claude".into(),
            HashMap::from([("plan-archive".into(), false)]),
        )]),
    };
    ProjectCliHooksService::write_state(&workspace, &state).unwrap();
    let service = ProjectCliHooksService::new(build_registry());
    service
        .sync_launch_hooks(
            &workspace.to_string_lossy(),
            &cwd.to_string_lossy(),
            "claude",
            Some(&binary),
        )
        .unwrap();
    let statuses = ClaudeAdapter::new()
        .get_project_hook_statuses(&cwd)
        .unwrap();
    assert!(statuses
        .iter()
        .any(|hook| hook.name == "session-resume-inject" && hook.enabled));
    assert!(statuses
        .iter()
        .any(|hook| hook.name == "plan-archive" && !hook.enabled));
    assert!(!workspace.join(".claude/settings.local.json").exists());
}

#[test]
fn set_project_cli_hook_enabled_persists_desired_state() {
    let dir = tempdir().unwrap();
    let hook_binary = dir.path().join("cc-panes-cli-hook");
    fs::write(&hook_binary, b"hook").unwrap();
    std::env::set_var("CC_PANES_CLI_HOOK_BINARY", &hook_binary);

    let service = ProjectCliHooksService::new(build_registry());
    let project_path = dir.path().join("project");
    fs::create_dir_all(&project_path).unwrap();

    service
        .set_project_cli_hook_enabled(
            project_path.to_string_lossy().as_ref(),
            "claude",
            "plan-archive",
            false,
        )
        .unwrap();

    let groups = service
        .list_project_cli_hooks(project_path.to_string_lossy().as_ref())
        .unwrap();
    let claude_group = groups
        .iter()
        .find(|group| group.cli_tool == "claude")
        .unwrap();
    let plan_hook = claude_group
        .hooks
        .iter()
        .find(|hook| hook.name == "plan-archive")
        .unwrap();

    assert!(!plan_hook.enabled);
    assert!(ProjectCliHooksService::get_state_path(&project_path).exists());

    std::env::remove_var("CC_PANES_CLI_HOOK_BINARY");
}

#[test]
fn startup_upgrade_only_rewrites_existing_legacy_hooks() {
    let dir = tempdir().unwrap();
    let project_path = dir.path().join("project");
    let settings_path = project_path.join(".claude").join("settings.local.json");
    fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
    let legacy_command = if cfg!(windows) {
        r#"if exist "C:\old\cc-panes-cli-hook.exe" "C:\old\cc-panes-cli-hook.exe" session-init"#
    } else {
        r#""/old/cc-panes-cli-hook" session-init"#
    };
    fs::write(
        &settings_path,
        serde_json::to_string_pretty(&serde_json::json!({
            "hooks": {
                "SessionStart": [{
                    "matcher": "startup|resume",
                    "hooks": [{
                        "type": "command",
                        "command": legacy_command
                    }]
                }]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let hook_binary = dir.path().join("cc-panes-cli-hook");
    fs::write(&hook_binary, b"hook").unwrap();

    let service = ProjectCliHooksService::new(build_registry());
    let upgraded = service
        .upgrade_existing_project_hooks_with(project_path.to_string_lossy().as_ref(), || {
            Ok(hook_binary.clone())
        })
        .unwrap();

    assert_eq!(upgraded, 1);
    let content = fs::read_to_string(settings_path).unwrap();
    if cfg!(windows) {
        assert!(!content.contains("if exist"));
    } else {
        assert!(content.contains("if [ -x"));
    }
    assert!(content.contains("session-init"));
}

#[test]
fn startup_upgrade_does_not_create_hooks_for_uninjected_project() {
    let dir = tempdir().unwrap();
    let project_path = dir.path().join("project");
    fs::create_dir_all(&project_path).unwrap();
    let service = ProjectCliHooksService::new(build_registry());
    let mut binary_resolved = false;

    let upgraded = service
        .upgrade_existing_project_hooks_with(project_path.to_string_lossy().as_ref(), || {
            binary_resolved = true;
            Err("binary should not be requested".to_string())
        })
        .unwrap();

    assert_eq!(upgraded, 0);
    assert!(!binary_resolved);
    assert!(!project_path.join(".claude").exists());
    assert!(!project_path.join(".codex").exists());
}
