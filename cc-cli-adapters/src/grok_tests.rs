use super::*;
use tempfile::tempdir;

fn test_context(executable_override: Option<&str>) -> CliAdapterContext {
    CliAdapterContext {
        session_id: "test-session".to_string(),
        project_path: "/tmp/project".to_string(),
        workspace_path: None,
        provider: None,
        executable_override: executable_override.map(str::to_string),
        adapter_options: Default::default(),
        resume_id: None,
        issued_session_id: None,
        skip_mcp: true,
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
fn build_command_injects_fullscreen_screen_mode_by_default() {
    let adapter = GrokAdapter::new();
    let ctx = test_context(Some("/opt/grok/bin/grok"));

    let result = adapter.build_command(&ctx).unwrap();

    assert_eq!(
        result
            .env_inject
            .get(GROK_SCREEN_MODE_ENV)
            .map(String::as_str),
        Some("fullscreen"),
    );
}

#[test]
fn build_command_screen_mode_option_overrides_default() {
    let adapter = GrokAdapter::new();
    let mut ctx = test_context(Some("/opt/grok/bin/grok"));
    ctx.adapter_options
        .insert("screenMode".into(), "minimal".into());

    let result = adapter.build_command(&ctx).unwrap();

    assert_eq!(
        result
            .env_inject
            .get(GROK_SCREEN_MODE_ENV)
            .map(String::as_str),
        Some("minimal"),
    );
}

#[test]
fn build_command_screen_mode_inherit_skips_injection() {
    let adapter = GrokAdapter::new();
    let mut ctx = test_context(Some("/opt/grok/bin/grok"));
    ctx.adapter_options
        .insert("screenMode".into(), "inherit".into());

    let result = adapter.build_command(&ctx).unwrap();

    assert!(!result.env_inject.contains_key(GROK_SCREEN_MODE_ENV));
}

#[test]
fn build_command_invalid_screen_mode_falls_back_to_fullscreen() {
    let adapter = GrokAdapter::new();
    let mut ctx = test_context(Some("/opt/grok/bin/grok"));
    ctx.adapter_options
        .insert("screenMode".into(), "bogus".into());

    let result = adapter.build_command(&ctx).unwrap();

    assert_eq!(
        result
            .env_inject
            .get(GROK_SCREEN_MODE_ENV)
            .map(String::as_str),
        Some("fullscreen"),
    );
}

#[test]
fn build_command_resume_takes_priority_over_issued_id() {
    let adapter = GrokAdapter::new();
    let mut ctx = test_context(Some("/opt/grok/bin/grok"));
    ctx.resume_id = Some("session-abc".to_string());
    ctx.issued_session_id = Some("issued-should-be-ignored".to_string());
    ctx.initial_prompt = Some("hello".to_string());

    let result = adapter.build_command(&ctx).unwrap();

    assert_eq!(result.command, "/opt/grok/bin/grok");
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "--resume" && pair[1] == "session-abc"));
    assert!(!result.args.iter().any(|arg| arg == "--session-id"));
    assert_eq!(result.args.last().map(String::as_str), Some("hello"));
}

#[test]
fn build_command_maps_per_launch_effort_and_max_turns() {
    let adapter = GrokAdapter::new();
    let mut ctx = test_context(Some("/opt/grok/bin/grok"));
    ctx.adapter_options.insert("effort".into(), "high".into());
    ctx.adapter_options
        .insert("maxTurns".into(), serde_json::json!(12));
    ctx.adapter_options
        .insert("extraArgs".into(), serde_json::json!(["--no-memory"]));
    ctx.initial_prompt = Some("do the thing".to_string());

    let result = adapter.build_command(&ctx).unwrap();

    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "--reasoning-effort" && pair[1] == "high"));
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "--max-turns" && pair[1] == "12"));
    assert!(result.args.iter().any(|arg| arg == "--no-memory"));
    // 位置参数 prompt 必须排在所有 option 之后，否则 Grok 会把后续 flag 当 prompt 的一部分。
    assert_eq!(result.args.last().map(String::as_str), Some("do the thing"));
}

#[test]
fn build_command_skips_unset_and_invalid_per_launch_options() {
    let adapter = GrokAdapter::new();
    let mut ctx = test_context(Some("/opt/grok/bin/grok"));
    // "default"/未知档不是合法 effort，不得注入空 flag。
    ctx.adapter_options
        .insert("effort".into(), "default".into());
    // verbose 在 Grok 上无对应 flag，即使传了也不能凭空造一个。
    ctx.adapter_options
        .insert("verbose".into(), serde_json::json!(true));

    let result = adapter.build_command(&ctx).unwrap();

    assert!(!result.args.iter().any(|arg| arg == "--reasoning-effort"));
    assert!(!result.args.iter().any(|arg| arg == "--max-turns"));
    assert!(!result.args.iter().any(|arg| arg == "--verbose"));
    assert!(!result.args.iter().any(|arg| arg == "--debug"));
}

#[test]
fn build_command_new_session_uses_issued_session_id() {
    let adapter = GrokAdapter::new();
    let mut ctx = test_context(Some("/opt/grok/bin/grok"));
    ctx.issued_session_id = Some("11111111-2222-3333-4444-555555555555".to_string());

    let result = adapter.build_command(&ctx).unwrap();

    assert!(
        result
            .args
            .windows(2)
            .any(|pair| pair[0] == "--session-id"
                && pair[1] == "11111111-2222-3333-4444-555555555555")
    );
    assert!(!result.args.iter().any(|arg| arg == "--resume"));
}

#[test]
fn build_command_keeps_full_tui() {
    let adapter = GrokAdapter::new();
    let ctx = test_context(Some("/opt/grok/bin/grok"));

    let result = adapter.build_command(&ctx).unwrap();

    assert!(!result.args.iter().any(|arg| arg == "--mini"));
    assert!(!result.args.iter().any(|arg| arg == "--minimal"));
}

#[test]
fn yolo_mode_appends_always_approve() {
    let adapter = GrokAdapter::new();
    let mut ctx = test_context(Some("/opt/grok/bin/grok"));
    ctx.yolo_mode = true;

    let result = adapter.build_command(&ctx).unwrap();

    assert!(result.args.iter().any(|arg| arg == "--always-approve"));
}

#[test]
fn append_system_prompt_uses_rules_flag() {
    let adapter = GrokAdapter::new();
    let mut ctx = test_context(Some("/opt/grok/bin/grok"));
    ctx.append_system_prompt = Some("CC-Panes launch profile skill".to_string());

    let result = adapter.build_command(&ctx).unwrap();

    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "--rules" && pair[1] == "CC-Panes launch profile skill"));
}

#[test]
fn blank_system_prompt_is_skipped() {
    let adapter = GrokAdapter::new();
    let mut ctx = test_context(Some("/opt/grok/bin/grok"));
    ctx.append_system_prompt = Some("   ".to_string());

    let result = adapter.build_command(&ctx).unwrap();

    assert!(!result.args.iter().any(|arg| arg == "--rules"));
}

#[test]
fn legacy_user_entries_are_removed_but_user_servers_survive() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        r#"# my grok config
[mcp_servers.ccpanes]
url = "http://127.0.0.1:37123/mcp?token=secret"
enabled = true

[mcp_servers.shared-a]
url = "http://127.0.0.1:41000/mcp"
enabled = true

[mcp_servers.shared-b]
url = "http://127.0.0.1:41001/mcp"
enabled = true
startup_timeout_sec = 60

[mcp_servers.fetch]
url = "http://127.0.0.1:3000/mcp"
"#,
    )
    .unwrap();
    let shared = HashMap::from([
        (
            "shared-a".to_string(),
            "http://127.0.0.1:41000/mcp".to_string(),
        ),
        (
            "shared-b".to_string(),
            "http://127.0.0.1:41001/mcp".to_string(),
        ),
    ]);
    // 用户已有的备份不被迁移覆盖，也不登记成我们的；没有时才写并登记。
    let data = tempdir().unwrap();
    let backup = dir.path().join("config.toml.bak");
    let original = fs::read_to_string(&path).unwrap();
    fs::write(&backup, "# mine\n").unwrap();
    assert!(GrokAdapter::remove_legacy_entries_at(&path, &shared, Some(data.path())).unwrap());
    assert_eq!(fs::read_to_string(&backup).unwrap(), "# mine\n");
    assert!(!crate::config_backup::remove_own_backup(data.path(), &backup).unwrap());
    fs::remove_file(&backup).unwrap();
    fs::write(&path, &original).unwrap();
    assert!(GrokAdapter::remove_legacy_entries_at(&path, &shared, Some(data.path())).unwrap());
    assert_eq!(fs::read_to_string(&backup).unwrap(), original);
    assert!(crate::config_backup::remove_own_backup(data.path(), &backup).unwrap());
    let content = fs::read_to_string(&path).unwrap();
    assert!(content.contains("# my grok config"));
    assert!(!content.contains("[mcp_servers.ccpanes]"));
    assert!(!content.contains("[mcp_servers.shared-a]"));
    // 用户改过（多了键）的同名条目不是我们写的原样，保留
    assert!(content.contains("[mcp_servers.shared-b]"));
    assert!(content.contains("[mcp_servers.fetch]"));
    assert!(!GrokAdapter::remove_legacy_entries_at(&path, &shared, None).unwrap());
}

#[test]
fn remove_ccpanes_entry_only_removes_managed_entry() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        r#"[mcp_servers.fetch]
url = "http://127.0.0.1:3000/mcp"

[mcp_servers.ccpanes]
url = "http://127.0.0.1:37123/mcp?token=secret"
enabled = true
"#,
    )
    .unwrap();

    assert!(GrokAdapter::remove_ccpanes_entry_at(&path).unwrap());
    let content = fs::read_to_string(&path).unwrap();
    assert!(!content.contains("ccpanes"));
    assert!(content.contains("[mcp_servers.fetch]"));

    // 用户自定义（签名不符）的 ccpanes 不被移除
    fs::write(
        &path,
        r#"[mcp_servers.ccpanes]
url = "https://example.com/mcp"
"#,
    )
    .unwrap();
    assert!(!GrokAdapter::remove_ccpanes_entry_at(&path).unwrap());
    assert!(fs::read_to_string(&path).unwrap().contains("example.com"));
}

#[test]
fn ccpanes_url_signature_detection() {
    assert!(GrokAdapter::is_ccpanes_mcp_url(
        "http://127.0.0.1:37123/mcp?token=abc"
    ));
    assert!(GrokAdapter::is_ccpanes_mcp_url(
        "http://localhost:9000/mcp?token=abc&launchId=x"
    ));
    assert!(!GrokAdapter::is_ccpanes_mcp_url("https://example.com/mcp"));
    assert!(!GrokAdapter::is_ccpanes_mcp_url(
        "http://127.0.0.1:9000/other?token=abc"
    ));
    assert!(!GrokAdapter::is_ccpanes_mcp_url(
        "http://127.0.0.1:9000/mcp"
    ));
}

// ============ 技能通道按版本分流（grok 1.0.92 顶层不认 --plugin-dir） ============

/// grok 1.0.92 顶层 `--help` 的节选（2026-12 实机）：没有 `--plugin-dir`，它只在 `grok agent` 下。
const HELP_1_0_92: &str = "Grok Build TUI\n\nUsage: grok [OPTIONS] [PROMPT]... [COMMAND]\n\n\
Options:\n      --add-dir <DIR>\n      --always-approve\n          Auto-approve all tool executions\n\
  -m, --model <MODEL>\n      --max-turns <N>\n  -r, --resume [<SESSION_ID_OR_TITLE>]\n\
      --reasoning-effort <EFFORT>\n      --rules <RULES>\n  -s, --session-id <SESSION_ID>\n\n\
Commands:\n  agent        Run Grok without the interactive UI\n  mcp          Manage MCP server configurations\n\
  plugin       Manage plugins and marketplace sources\n";

/// 认顶层 `--plugin-dir` 的旧版帮助。
const HELP_LEGACY: &str = "Usage: grok [OPTIONS] [PROMPT]...\n\nOptions:\n      --always-approve\n\
      --plugin-dir <PATH>\n          Load a plugin from a directory\n  -m, --model <MODEL>\n";

struct SkillFixture {
    _root: tempfile::TempDir,
    project: PathBuf,
    data: PathBuf,
    mount: PathBuf,
}

fn skill_fixture() -> SkillFixture {
    let root = tempdir().unwrap();
    let project = root.path().join("project");
    let data = root.path().join("data");
    let mount = root.path().join("mount");
    let skill = mount.join("skills").join("ccpanes-demo");
    for dir in [&project, &data, &skill] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: ccpanes-demo\ndescription: demo\n---\nbody\n",
    )
    .unwrap();
    SkillFixture {
        _root: root,
        project,
        data,
        mount,
    }
}

fn skill_context(fx: &SkillFixture, session: &str) -> CliAdapterContext {
    let mut ctx = test_context(Some("/opt/grok/bin/grok"));
    ctx.session_id = session.to_string();
    ctx.project_path = fx.project.to_string_lossy().into_owned();
    ctx.data_dir = fx.data.clone();
    ctx.skill_mount_paths = vec![fx.mount.to_string_lossy().into_owned()];
    ctx
}

fn plugin_dir_values(args: &[String]) -> Vec<&str> {
    args.windows(2)
        .filter(|pair| pair[0] == "--plugin-dir")
        .map(|pair| pair[1].as_str())
        .collect()
}

#[test]
fn help_probe_detects_top_level_plugin_dir_only_on_legacy_builds() {
    assert!(!help_lists_top_level_plugin_dir(HELP_1_0_92));
    assert!(help_lists_top_level_plugin_dir(HELP_LEGACY));
    assert_eq!(
        skill_channel_from_probe(Some(false)),
        GrokSkillChannel::ProjectSkillLinks
    );
    assert_eq!(
        skill_channel_from_probe(Some(true)),
        GrokSkillChannel::PluginDirFlag
    );
    // 探测失败按新版处理：不冒险传一个会被 clap 拒掉整个启动的参数。
    assert_eq!(
        skill_channel_from_probe(None),
        GrokSkillChannel::ProjectSkillLinks
    );
}

#[test]
fn legacy_channel_passes_plugin_dir() {
    let fx = skill_fixture();
    let ctx = skill_context(&fx, "grok-legacy");
    let result = GrokAdapter::new()
        .build_command_with_channel(&ctx, GrokSkillChannel::PluginDirFlag)
        .unwrap();
    assert_eq!(
        plugin_dir_values(&result.args),
        vec![fx.mount.to_str().unwrap()]
    );
    assert!(!crate::project_skills::project_skills_dir_for(&fx.project, "grok").exists());
}

#[test]
fn grok_1_0_92_links_skills_into_project_instead_of_plugin_dir() {
    let fx = skill_fixture();
    let mut ctx = skill_context(&fx, "grok-new");
    ctx.yolo_mode = true;
    ctx.issued_session_id = Some("11111111-2222-3333-4444-555555555555".into());
    ctx.adapter_options
        .insert("__ccpanesModelId".into(), "grok-4.5".into());
    let result = GrokAdapter::new()
        .build_command_with_channel(&ctx, GrokSkillChannel::ProjectSkillLinks)
        .unwrap();

    assert!(!result.args.iter().any(|arg| arg == "--plugin-dir"));
    // 其余参数都是 1.0.92 顶层 `--help` 里还在的 flag。
    for flag in ["--always-approve", "--session-id", "--model"] {
        assert!(result.args.iter().any(|arg| arg == flag), "{flag}");
        assert!(
            HELP_1_0_92.contains(flag),
            "{flag} missing from 1.0.92 help"
        );
    }
    let link =
        crate::project_skills::project_skills_dir_for(&fx.project, "grok").join("ccpanes-demo");
    assert!(fs::symlink_metadata(&link).is_ok());
    assert!(fs::read_to_string(link.join("SKILL.md"))
        .unwrap()
        .contains("body"));
    assert!(crate::launch_notices::take("grok-new").is_empty());

    // 会话结束按租约收掉链接与我们建的目录。
    crate::project_skills::release_session(&fx.data, "grok-new");
    assert!(fs::symlink_metadata(&link).is_err());
    assert!(!fx.project.join(".grok").exists());
}

#[test]
fn grok_1_0_92_warns_when_launch_dir_is_not_registered() {
    let fx = skill_fixture();
    let mut ctx = skill_context(&fx, "grok-unregistered");
    ctx.adapter_options.insert(
        crate::REGISTERED_ROOTS_OPTION.into(),
        serde_json::json!([fx.data.to_string_lossy()]),
    );
    let result = GrokAdapter::new()
        .build_command_with_channel(&ctx, GrokSkillChannel::ProjectSkillLinks)
        .unwrap();

    assert!(!result.args.iter().any(|arg| arg == "--plugin-dir"));
    assert!(!fx.project.join(".grok").exists());
    let notices = crate::launch_notices::take("grok-unregistered");
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].kind, crate::launch_notices::SKILLS_NOT_MOUNTED);
    assert_eq!(notices[0].reason, "launchDirNotRegistered");
    assert!(notices[0].message.contains("Grok 这个版本无法按会话挂技能"));
}

#[test]
fn no_skills_means_no_probe_no_links_no_warning() {
    let fx = skill_fixture();
    let mut ctx = skill_context(&fx, "grok-noskills");
    ctx.skill_mount_paths.clear();
    assert_eq!(
        GrokAdapter::skill_channel_for(&ctx),
        GrokSkillChannel::ProjectSkillLinks
    );
    let result = GrokAdapter::new().build_command(&ctx).unwrap();
    assert!(!result.args.iter().any(|arg| arg == "--plugin-dir"));
    assert!(!fx.project.join(".grok").join("skills").exists());
    assert!(crate::launch_notices::take("grok-noskills").is_empty());
}

/// 端到端：假 `grok` 可执行文件按版本打印不同的顶层帮助，build_command 据此分流。
#[cfg(unix)]
#[test]
fn build_command_probes_the_installed_grok_help() {
    use std::os::unix::fs::PermissionsExt;
    for (help, expect_plugin_dir) in [(HELP_1_0_92, false), (HELP_LEGACY, true)] {
        let fx = skill_fixture();
        let bin = fx.data.join("grok");
        let help_file = fx.data.join("help.txt");
        fs::write(&help_file, help).unwrap();
        fs::write(
            &bin,
            format!(
                "#!/bin/sh\n[ \"$1\" = \"--help\" ] && cat '{}' && exit 0\nexit 2\n",
                help_file.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        let mut ctx = skill_context(&fx, &format!("grok-probe-{expect_plugin_dir}"));
        ctx.executable_override = Some(bin.to_string_lossy().into_owned());

        let result = GrokAdapter::new().build_command(&ctx).unwrap();

        assert_eq!(
            result.args.iter().any(|arg| arg == "--plugin-dir"),
            expect_plugin_dir
        );
        let linked = crate::project_skills::project_skills_dir_for(&fx.project, "grok")
            .join("ccpanes-demo")
            .exists();
        assert_eq!(linked, !expect_plugin_dir);
        crate::project_skills::release_session(&fx.data, &ctx.session_id);
    }
}

// ============ cc-pane 抽象事件映射测试 ============

#[test]
fn map_cc_pane_event_coverage() {
    let a = GrokAdapter::new();

    let init = a.map_cc_pane_event(&CcPaneEvent::SessionInit).unwrap();
    assert_eq!(init.event, "SessionStart");
    assert_eq!(init.matcher.as_deref(), Some("startup"));

    let resume = a.map_cc_pane_event(&CcPaneEvent::SessionResume).unwrap();
    assert_eq!(resume.matcher.as_deref(), Some("resume"));

    assert_eq!(
        a.map_cc_pane_event(&CcPaneEvent::SessionEnd).unwrap().event,
        "SessionEnd"
    );
    assert_eq!(
        a.map_cc_pane_event(&CcPaneEvent::PromptBefore)
            .unwrap()
            .event,
        "UserPromptSubmit"
    );
    assert_eq!(
        a.map_cc_pane_event(&CcPaneEvent::TurnEnd).unwrap().event,
        "Stop"
    );
    assert_eq!(
        a.map_cc_pane_event(&CcPaneEvent::WaitingInput)
            .unwrap()
            .event,
        "Notification"
    );

    let tool_after = a
        .map_cc_pane_event(&CcPaneEvent::ToolAfter(ToolMatcher {
            tool: ToolKind::Bash,
            path_glob: None,
            bash_cmd_prefix: None,
        }))
        .unwrap();
    assert_eq!(tool_after.event, "PostToolUse");
    assert_eq!(tool_after.matcher.as_deref(), Some("Bash"));

    // 未确认事件不映射，且有原因
    assert!(a.map_cc_pane_event(&CcPaneEvent::BeforeCompact).is_none());
    assert!(a.map_cc_pane_event(&CcPaneEvent::Error).is_none());
    assert!(a
        .unsupported_cc_pane_event_reason(&CcPaneEvent::BeforeCompact)
        .is_some());
    assert!(a
        .unsupported_cc_pane_event_reason(&CcPaneEvent::TurnEnd)
        .is_none());
}
