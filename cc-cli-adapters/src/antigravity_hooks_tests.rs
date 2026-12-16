use super::*;

fn all_enabled() -> HashMap<String, bool> {
    HashMap::new()
}

fn ctx_for(dir: &Path, binary: Option<&str>) -> CliAdapterContext {
    let mut ctx = CliAdapterContext {
        project_path: dir.to_string_lossy().into_owned(),
        ..crate::antigravity::tests::context()
    };
    if let Some(binary) = binary {
        ctx.adapter_options
            .insert(crate::HOOK_BINARY_OPTION.to_string(), json!(binary));
    }
    ctx
}

#[test]
fn session_document_has_owned_named_hooks_in_agy_shape() {
    let dir = tempfile::tempdir().unwrap();
    sync_project_hooks(dir.path(), None, &all_enabled()).unwrap();

    let doc = session_document(&ctx_for(
        dir.path(),
        Some("/opt/CC Panes/cc-panes-cli-hook"),
    ))
    .unwrap();
    assert_eq!(doc.len(), HOOK_DEFS.len());
    assert!(doc.keys().all(|key| key.starts_with(OWNED_HOOK_PREFIX)));

    // 平铺事件：处理器数组直接挂在事件下
    let session = &doc["cc-panes-session-inject"]["SessionStart"][0];
    assert_eq!(session["type"], "command");
    assert_eq!(session["timeout"], 10);
    let command = session["command"].as_str().unwrap();
    if !cfg!(windows) {
        assert_eq!(
            command,
            "if [ -x '/opt/CC Panes/cc-panes-cli-hook' ]; then '/opt/CC Panes/cc-panes-cli-hook' session-init; else echo '{}'; fi"
        );
    }
    assert!(
        doc["cc-panes-state-prompt-before"]["PreInvocation"][0]["command"]
            .as_str()
            .unwrap()
            .contains(" prompt-before")
    );
    assert!(doc["cc-panes-state-turn-end"]["Stop"][0]["command"]
        .as_str()
        .unwrap()
        .contains(" turn-end"));

    // 工具事件：{matcher, hooks} 分组
    let tool = &doc["cc-panes-state-tool-after"]["PostToolUse"][0];
    assert_eq!(tool["matcher"], "*");
    assert!(tool["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .contains(" tool-after"));
    // PreToolUse 的 `{}` 会被 agy 当成拒绝，绝不能装
    assert!(doc.values().all(|hook| hook.get("PreToolUse").is_none()));

    // .ccpanes/.gitignore 守卫挡住缓存目录
    assert!(dir.path().join(".ccpanes/.gitignore").is_file());
}

#[test]
fn cache_stores_structured_toggles_only() {
    let dir = tempfile::tempdir().unwrap();
    let desired = HashMap::from([("state-tool-after".to_string(), false)]);
    sync_project_hooks(dir.path(), Some(Path::new("/bin/hook")), &desired).unwrap();

    let raw = fs::read_to_string(project_hooks_cache_path(dir.path())).unwrap();
    let cache: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(cache["schema"], CACHE_SCHEMA);
    assert_eq!(cache["hooks"]["state-tool-after"], false);
    assert_eq!(cache["hooks"]["session-inject"], true);
    assert!(!raw.contains("/bin/hook"), "no install path in the cache");
}

#[test]
fn statuses_follow_the_cache_document_and_toggles() {
    let dir = tempfile::tempdir().unwrap();
    let statuses = project_hook_statuses(dir.path()).unwrap();
    assert_eq!(statuses.len(), HOOK_DEFS.len());
    assert!(statuses.iter().all(|s| s.supported && !s.enabled));

    let desired = HashMap::from([("state-tool-after".to_string(), false)]);
    sync_project_hooks(dir.path(), Some(Path::new("/bin/hook")), &desired).unwrap();
    let statuses = project_hook_statuses(dir.path()).unwrap();
    for status in statuses {
        assert_eq!(status.enabled, status.name != "state-tool-after");
    }
}

/// 全关写一条显式记录（不删文件），且不需要 cli-hook 二进制。
#[test]
fn all_disabled_writes_an_explicit_off_record_and_needs_no_binary() {
    let dir = tempfile::tempdir().unwrap();
    sync_project_hooks(dir.path(), Some(Path::new("/bin/hook")), &all_enabled()).unwrap();
    let desired: HashMap<String, bool> = HOOK_DEFS
        .iter()
        .map(|def| (def.name.to_string(), false))
        .collect();

    sync_project_hooks(dir.path(), None, &desired).unwrap();

    let toggles = read_toggles(&project_hooks_cache_path(dir.path()))
        .unwrap()
        .expect("explicit all-off record");
    assert!(toggles.values().all(|enabled| !enabled));
    assert!(project_hook_statuses(dir.path())
        .unwrap()
        .iter()
        .all(|status| !status.enabled));
    assert!(session_document(&ctx_for(dir.path(), Some("/bin/hook"))).is_none());
}

#[test]
fn cleanup_removes_only_our_cache_file() {
    let dir = tempfile::tempdir().unwrap();
    let user_hooks = dir.path().join(".agents/hooks.json");
    fs::create_dir_all(user_hooks.parent().unwrap()).unwrap();
    fs::write(&user_hooks, r#"{"mine":{"Stop":[]}}"#).unwrap();
    sync_project_hooks(dir.path(), Some(Path::new("/bin/hook")), &all_enabled()).unwrap();

    let removed = cleanup_project_hooks(dir.path()).unwrap();

    assert_eq!(removed, vec![project_hooks_cache_path(dir.path())]);
    assert!(user_hooks.is_file());
    assert!(cleanup_project_hooks(dir.path()).unwrap().is_empty());
}

/// v1 缓存（整份 hooks 文档）按「键在即开」读；别人手改进去的键不认。
#[test]
fn legacy_document_cache_reads_as_toggles() {
    let dir = tempfile::tempdir().unwrap();
    let cache = project_hooks_cache_path(dir.path());
    fs::create_dir_all(cache.parent().unwrap()).unwrap();
    fs::write(
        &cache,
        r#"{"cc-panes-state-turn-end":{"Stop":[]},"someone-else":{"Stop":[]}}"#,
    )
    .unwrap();

    let doc = session_document(&ctx_for(dir.path(), Some("/bin/hook"))).unwrap();

    assert_eq!(
        doc.keys().cloned().collect::<Vec<_>>(),
        vec!["cc-panes-state-turn-end".to_string()]
    );
}

#[test]
fn unreadable_cache_or_unknown_binary_installs_nothing() {
    let dir = tempfile::tempdir().unwrap();
    sync_project_hooks(dir.path(), None, &all_enabled()).unwrap();
    assert!(session_document(&ctx_for(dir.path(), None)).is_none());

    fs::write(project_hooks_cache_path(dir.path()), "{not json").unwrap();
    assert!(session_document(&ctx_for(dir.path(), Some("/bin/hook"))).is_none());
}

/// 审阅 #8：登记过的启动目录（工作空间根 / 显式 cwd）卸载时清掉缓存，不碰用户文件。
#[test]
fn recorded_cache_dirs_are_cleaned_on_uninstall() {
    let data = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    for dir in [workspace.path(), cwd.path()] {
        sync_project_hooks(dir, None, &all_enabled()).unwrap();
        record_hook_cache_dir(data.path(), dir);
        record_hook_cache_dir(data.path(), dir);
    }
    let user_file = cwd.path().join(".ccpanes/.cache/other.json");
    fs::write(&user_file, "{}").unwrap();
    assert_eq!(
        fs::read_dir(data.path().join(HOOK_CACHE_LEDGER_DIR))
            .unwrap()
            .count(),
        2
    );

    let (mut removed, failed) = cleanup_recorded_hook_caches(data.path());

    removed.sort();
    let mut expected = vec![
        project_hooks_cache_path(workspace.path()),
        project_hooks_cache_path(cwd.path()),
    ];
    expected.sort();
    assert_eq!(removed, expected);
    assert!(failed.is_empty());
    assert!(user_file.is_file());
    assert!(!data.path().join(HOOK_CACHE_LEDGER_DIR).exists());
    // 再跑一次是 no-op
    assert!(cleanup_recorded_hook_caches(data.path()).0.is_empty());
}

#[test]
fn system_prompt_is_a_cat_of_the_prebuilt_session_start_output() {
    let staging = tempfile::tempdir().unwrap();
    let prompt = "Follow the spec.\nQuote: \"it's\"";

    let (name, body) = stage_system_prompt(staging.path(), prompt).unwrap();

    assert_eq!(name, SYSTEM_PROMPT_HOOK);
    let file = staging.path().join(".ccpanes/system-prompt.json");
    let output: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(
        output,
        json!({"injectSteps": [{"systemMessage": {
            "systemMessage": format!("{SYSTEM_PROMPT_PREFACE}\n\n{prompt}")
        }}]})
    );
    let command = body["SessionStart"][0]["command"].as_str().unwrap();
    if !cfg!(windows) {
        assert_eq!(command, format!("cat '{}'", file.display()));
        // 真的跑一遍：sh -c 输出的就是 agy 要的 JSON
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(command)
            .output()
            .unwrap();
        let echoed: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(echoed, output);
    }
}

/// 审阅 #9：Windows 命令的字符串形态（这台机器上验证不了 cmd 的执行，只锁定写法）。
#[test]
fn windows_hook_command_quotes_awkward_paths() {
    let cases = [
        (
            r"C:\Program Files (x86)\CC Panes\cc-panes-cli-hook.exe",
            r#"if exist "C:\Program Files (x86)\CC Panes\cc-panes-cli-hook.exe" ("C:\Program Files (x86)\CC Panes\cc-panes-cli-hook.exe" turn-end) else (echo {})"#,
        ),
        (
            r"C:\Users\吴\AppData\Local\cc&panes\hook.exe",
            r#"if exist "C:\Users\吴\AppData\Local\cc&panes\hook.exe" ("C:\Users\吴\AppData\Local\cc&panes\hook.exe" turn-end) else (echo {})"#,
        ),
        (
            r"D:\100%\hook.exe",
            r#"if exist "D:\100"^%"\hook.exe" ("D:\100"^%"\hook.exe" turn-end) else (echo {})"#,
        ),
    ];
    for (path, expected) in cases {
        assert_eq!(windows_hook_command(Path::new(path), "turn-end"), expected);
    }
    // 二进制缺失分支输出的是合法 JSON（cmd 的 echo 原样输出 `{}`）
    let command = windows_hook_command(Path::new(r"C:\x.exe"), "turn-end");
    let fallback = command
        .rsplit_once("(echo ")
        .map(|(_, rest)| rest.trim_end_matches(')'))
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(fallback).unwrap(), json!({}));
    assert_eq!(cmd_quote(r"C:\a b\p.json"), r#""C:\a b\p.json""#);
}

/// Unix 形态真的跑一遍：空格 / 括号 / 单引号 / `$` / Unicode 路径都能执行；缺失时输出 `{}`。
#[cfg(unix)]
#[test]
fn unix_hook_command_runs_awkward_paths_and_falls_back_to_json() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join("CC Panes (beta) it's $HOME 吴");
    fs::create_dir_all(&bin_dir).unwrap();
    let binary = bin_dir.join("cc-panes-cli-hook");
    fs::write(&binary, "#!/bin/sh\nprintf '{\"sub\":\"%s\"}' \"$1\"\n").unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();

    let run = |command: String| {
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(command)
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    assert_eq!(
        run(unix_hook_command(&binary, "turn-end")),
        json!({"sub": "turn-end"})
    );
    assert_eq!(
        run(unix_hook_command(&bin_dir.join("missing"), "turn-end")),
        json!({})
    );
}

#[test]
fn event_mapping_matches_agy_hook_surface() {
    let any = ToolMatcher::any();
    let cases = [
        (CcPaneEvent::SessionInit, Some("SessionStart")),
        (CcPaneEvent::PromptBefore, Some("PreInvocation")),
        (CcPaneEvent::ToolBefore(any.clone()), None),
        (CcPaneEvent::ToolAfter(any.clone()), Some("PostToolUse")),
        (CcPaneEvent::TurnEnd, Some("Stop")),
        (CcPaneEvent::Error, Some("Stop")),
        (CcPaneEvent::SessionResume, None),
        (CcPaneEvent::SessionEnd, None),
        (CcPaneEvent::BeforeCompact, None),
        (CcPaneEvent::WaitingInput, None),
    ];
    for (event, expected) in cases {
        let binding = map_cc_pane_event(&event);
        assert_eq!(binding.as_ref().map(|b| b.event.as_str()), expected);
        assert_eq!(
            unsupported_cc_pane_event_reason(&event).is_some(),
            expected.is_none(),
            "{event:?}"
        );
    }
    let bash = ToolMatcher {
        tool: ToolKind::Bash,
        ..ToolMatcher::any()
    };
    assert_eq!(render_tool_matcher(&bash), "run_command");
    assert_eq!(render_tool_matcher(&any), "*");
}
