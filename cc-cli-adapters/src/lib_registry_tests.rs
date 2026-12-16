use super::*;

/// 检测要睡一会儿的假适配器：记录被检测的次数。
struct SlowAdapter {
    info: CliToolInfo,
    capabilities: CliToolCapabilities,
    installed: bool,
    calls: std::sync::atomic::AtomicUsize,
}

impl SlowAdapter {
    fn new(id: &str, installed: bool) -> Self {
        Self {
            info: CliToolInfo {
                id: id.to_string(),
                ..CliToolInfo::default()
            },
            capabilities: CliToolCapabilities::default(),
            installed,
            calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl CliToolAdapter for SlowAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &crate::claude::DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }
    fn capabilities(&self) -> &CliToolCapabilities {
        &self.capabilities
    }
    fn build_command(&self, _ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        anyhow::bail!("not used")
    }
    fn detect(&self) -> CliToolInfo {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(200));
        CliToolInfo {
            installed: self.installed,
            ..self.info.clone()
        }
    }
}

#[test]
fn detect_all_runs_in_parallel_keeps_order_and_rechecks_missing_tools() {
    let adapters: Vec<Arc<SlowAdapter>> = [("a", true), ("b", false), ("c", true), ("d", true)]
        .into_iter()
        .map(|(id, installed)| Arc::new(SlowAdapter::new(id, installed)))
        .collect();
    let mut registry = CliToolRegistry::new();
    for adapter in &adapters {
        registry.register(adapter.clone());
    }
    let started = Instant::now();
    let infos = registry.detect_all();
    let elapsed = started.elapsed();
    let ids: Vec<&str> = infos.iter().map(|info| info.id.as_str()).collect();
    assert_eq!(ids, ["a", "b", "c", "d"]);
    // 串行要 4×200ms + 补测 200ms；并行一轮 + 补测约 400ms
    assert!(elapsed < Duration::from_millis(800), "took {elapsed:?}");
    let calls: Vec<usize> = adapters
        .iter()
        .map(|adapter| adapter.calls.load(std::sync::atomic::Ordering::SeqCst))
        .collect();
    // 报 not found 的工具串行补测一次，已装的不重测
    assert_eq!(calls, [1, 2, 1, 1]);
}

#[test]
fn guarded_hook_command_is_silent_when_binary_is_missing() {
    let posix = build_guarded_hook_command(
        Path::new("/opt/CC Panes/it's-hook"),
        "session-end",
        HookCommandShell::Posix,
    );
    assert_eq!(
        posix,
        "if [ -x '/opt/CC Panes/it'\\''s-hook' ]; then '/opt/CC Panes/it'\\''s-hook' session-end; fi"
    );

    let windows = build_guarded_hook_command(
        Path::new(r"C:\Program Files\CC-Panes\cc-panes-cli-hook.exe"),
        "session-end",
        HookCommandShell::Windows,
    );
    assert_eq!(
        windows,
        r#"if exist "C:\Program Files\CC-Panes\cc-panes-cli-hook.exe" "C:\Program Files\CC-Panes\cc-panes-cli-hook.exe" session-end"#
    );
    assert!(is_guarded_hook_command(&windows));
    assert!(!is_guarded_hook_command(
        r#"cmd.exe /D /C if exist "C:\Program Files\CC-Panes\cc-panes-cli-hook.exe" "C:\Program Files\CC-Panes\cc-panes-cli-hook.exe" session-end"#
    ));
}

#[cfg(windows)]
#[test]
fn windows_hook_command_passes_json_stdin_without_nested_shell() {
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    let probe = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
        .join("findstr.exe");
    assert!(
        probe.is_file(),
        "test probe is missing: {}",
        probe.display()
    );

    let command = build_guarded_hook_command(&probe, "session_id", HookCommandShell::Windows);
    assert!(
        !command.starts_with("cmd.exe "),
        "hook must not add a nested shell"
    );

    let mut child = Command::new("cmd.exe")
        .args(["/D", "/S", "/C"])
        .raw_arg(&command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"{\"session_id\":\"stdin-check\"}\r\n")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "hook command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        r#"{"session_id":"stdin-check"}"#,
        "command={command:?} stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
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
fn builtin_registry_matches_desktop_adapter_set() {
    let registry = CliToolRegistry::with_builtin_adapters();
    let ids = registry
        .list_tools()
        .into_iter()
        .map(|tool| tool.id.as_str())
        .collect::<Vec<_>>();

    assert_eq!(
        ids,
        vec![
            "claude",
            "codex",
            "gemini",
            "kimi",
            "opencode",
            "cursor",
            "grok",
            "pi",
            "omp",
            "jcode",
            "antigravity",
            "kiro",
            "fx",
            "muse",
            "freehand"
        ]
    );
    assert!(registry.get("claude").is_some());
    assert!(registry.get("codex").is_some());
    assert!(registry.get("opencode").unwrap().can_report_task_result());
    // docs/110 批 2：gemini 经项目 `.gemini/settings.json` 拿到 ccpanes MCP，能回报结果
    assert!(registry.get("gemini").unwrap().can_report_task_result());
    assert!(registry.get("pi").unwrap().can_report_task_result());
    // omp shares Pi's CLI surface but not its structured RPC wiring yet.
    assert!(!registry.get("omp").unwrap().can_report_task_result());
}

#[test]
fn builtin_adapters_derive_portable_skill_delivery_modes() {
    let registry = CliToolRegistry::with_builtin_adapters();

    assert_eq!(
        registry.get("claude").unwrap().skill_delivery_modes(),
        vec![
            SkillDeliveryMode::NativeCommand,
            SkillDeliveryMode::NativeSkill,
            SkillDeliveryMode::SessionPrompt,
        ]
    );
    assert_eq!(
        registry.get("codex").unwrap().skill_delivery_modes(),
        vec![
            SkillDeliveryMode::NativeSkill,
            SkillDeliveryMode::SessionPrompt
        ]
    );
    assert_eq!(
        registry.get("opencode").unwrap().skill_delivery_modes(),
        vec![SkillDeliveryMode::SessionPrompt]
    );
    assert!(registry
        .get("gemini")
        .unwrap()
        .skill_delivery_modes()
        .is_empty());
}

#[test]
fn context_resolve_command_prefers_trimmed_override() {
    let ctx = test_context(Some("  C:\\Tools\\claude-wrapper.exe  "));

    assert_eq!(
        ctx.resolve_command("definitely-not-installed").unwrap(),
        "C:\\Tools\\claude-wrapper.exe"
    );
}

#[test]
fn context_resolve_command_strips_wrapping_quotes_from_override() {
    let ctx = test_context(Some(
        r#"  "C:\Program Files\claude-wrapper\claude-wrapper.exe"  "#,
    ));

    assert_eq!(
        ctx.resolve_command("definitely-not-installed").unwrap(),
        r"C:\Program Files\claude-wrapper\claude-wrapper.exe"
    );
}

#[test]
fn context_resolve_command_ignores_blank_override() {
    let ctx = test_context(Some("  "));

    let err = ctx.resolve_command("definitely-not-installed").unwrap_err();
    assert!(err
        .to_string()
        .contains("definitely-not-installed CLI not found"));
}

/// 标准 npm `.cmd` shim 末行的真实模板（opencode-ai 包）。
const NPM_SHIM_CMD: &str = "@ECHO off\r\n\
GOTO start\r\n\
:find_dp0\r\n\
SET dp0=%~dp0\r\n\
EXIT /b\r\n\
:start\r\n\
SETLOCAL\r\n\
CALL :find_dp0\r\n\
\r\n\
IF EXIST \"%dp0%\\node.exe\" (\r\n\
  SET \"_prog=%dp0%\\node.exe\"\r\n\
) ELSE (\r\n\
  SET \"_prog=node\"\r\n\
  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n\
)\r\n\
\r\n\
endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\opencode-ai\\bin\\opencode\" %*\r\n";

fn fresh_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ccpanes_shim_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn find_executable_prefers_cmd_shim_over_bare_sh_script_on_windows() {
    let dir = fresh_dir("bare_sh");
    // npm 全局安装同时生成扩展名缺失的 sh 脚本与 .cmd shim
    std::fs::write(dir.join("opencode"), b"#!/bin/sh\n").unwrap();
    std::fs::write(dir.join("opencode.cmd"), b"@ECHO off\r\n").unwrap();

    // Windows 语义（extensions 非空）：必须选 .cmd，不能命中裸 sh 脚本
    let found = find_executable_in_dirs(
        "opencode",
        std::slice::from_ref(&dir),
        &[".exe".to_string(), ".cmd".to_string()],
    )
    .expect("should find executable");
    assert_eq!(found, dir.join("opencode.cmd"));

    // 非 Windows 语义（extensions 为空）：裸文件即真实二进制，保持原行为
    let found_unix = find_executable_in_dirs("opencode", std::slice::from_ref(&dir), &[])
        .expect("should find executable");
    assert_eq!(found_unix, dir.join("opencode"));
}

/// `find_executable_in_dirs` 早就会避开裸 sh 脚本，但 `resolve_executable`
/// 先调 `which`，命中裸文件就直接返回，那段修复永远执行不到 ——
/// 实测导致 claude 被解析成 `...\nodejs\claude`（sh shim），
/// spawn 报 `os error 193`。这个守卫就是让 which 的结果必须先过扩展名这关。
#[test]
fn which_result_without_executable_extension_is_rejected_on_windows() {
    let dir = fresh_dir("which_guard");
    let bare = dir.join("claude");
    let cmd = dir.join("claude.cmd");
    std::fs::write(&bare, b"#!/bin/sh\n").unwrap();
    std::fs::write(&cmd, b"@ECHO off\r\n").unwrap();

    #[cfg(windows)]
    {
        assert!(
            !is_directly_executable(&bare),
            "裸 sh shim 不可直接 spawn，必须被拒"
        );
        assert!(is_directly_executable(&cmd), ".cmd 应被接受");
        assert!(is_directly_executable(&dir.join("claude.exe")));
        // 被拒之后应落到扩展名感知的查找，选中 .cmd
        let fallback = find_executable_in_dirs(
            "claude",
            std::slice::from_ref(&dir),
            &[".exe".to_string(), ".cmd".to_string()],
        )
        .expect("should fall back to the .cmd shim");
        assert_eq!(fallback, cmd);
    }

    #[cfg(not(windows))]
    {
        // 非 Windows 上可执行位由 OS 判断，不做扩展名限制
        assert!(is_directly_executable(&bare));
    }
}

#[test]
fn parse_npm_shim_entry_extracts_js_entry() {
    let dir = fresh_dir("parse");
    let shim = dir.join("opencode.cmd");
    std::fs::write(&shim, NPM_SHIM_CMD).unwrap();

    // 入口文件必须真实存在（parser 会 is_file() 校验）。
    let entry = dir
        .join("node_modules")
        .join("opencode-ai")
        .join("bin")
        .join("opencode");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, b"#!/usr/bin/env node\n").unwrap();

    let parsed = parse_npm_shim_entry(&shim).expect("should parse npm shim entry");
    assert_eq!(parsed, entry);
}

#[test]
fn parse_npm_shim_entry_returns_none_when_entry_missing() {
    let dir = fresh_dir("parse_missing");
    let shim = dir.join("opencode.cmd");
    std::fs::write(&shim, NPM_SHIM_CMD).unwrap();
    // 不创建 node_modules 入口 → 解析应失败。
    assert!(parse_npm_shim_entry(&shim).is_none());
}

#[test]
fn rewrite_passes_through_non_batch_command() {
    let args = vec!["--help".to_string()];
    let (command, out_args) =
        rewrite_windows_npm_shim("C:\\bin\\codex.exe".to_string(), args.clone());
    assert_eq!(command, "C:\\bin\\codex.exe");
    assert_eq!(out_args, args);
}

#[cfg(windows)]
#[test]
fn rewrite_batch_shim_runs_node_with_entry() {
    let dir = fresh_dir("rewrite");
    let shim = dir.join("opencode.cmd");
    std::fs::write(&shim, NPM_SHIM_CMD).unwrap();

    // 相邻 node.exe（node_for_npm_shim 优先选用）。
    let node = dir.join("node.exe");
    std::fs::write(&node, b"").unwrap();

    let entry = dir
        .join("node_modules")
        .join("opencode-ai")
        .join("bin")
        .join("opencode");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, b"").unwrap();

    let (command, out_args) = rewrite_windows_npm_shim(
        shim.to_string_lossy().into_owned(),
        vec!["hello prompt".to_string()],
    );

    assert_eq!(command, node.to_string_lossy());
    assert_eq!(
        out_args,
        vec![
            entry.to_string_lossy().into_owned(),
            "hello prompt".to_string()
        ]
    );
}

#[cfg(windows)]
#[test]
fn resolve_launch_rewrites_explicit_batch_override() {
    let dir = fresh_dir("override_rewrite");
    let shim = dir.join("opencode.cmd");
    std::fs::write(&shim, NPM_SHIM_CMD).unwrap();
    let node = dir.join("node.exe");
    std::fs::write(&node, b"").unwrap();
    let entry = dir
        .join("node_modules")
        .join("opencode-ai")
        .join("bin")
        .join("opencode");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, b"").unwrap();

    let ctx = test_context(Some(&shim.to_string_lossy()));
    let (command, args) = ctx
        .resolve_launch("unused", vec!["--version".to_string()])
        .unwrap();
    assert_eq!(command, node.to_string_lossy());
    assert_eq!(
        args,
        vec![
            entry.to_string_lossy().into_owned(),
            "--version".to_string()
        ]
    );
}

#[test]
fn parse_npm_shim_entry_falls_back_to_sibling_exe() {
    let dir = fresh_dir("parse_exe");
    let shim = dir.join("opencode.cmd");
    std::fs::write(&shim, NPM_SHIM_CMD).unwrap();

    // 只创建 PE 二进制入口（无扩展名的入口文件不存在），parser 应回退到 .exe。
    let exe_entry = dir
        .join("node_modules")
        .join("opencode-ai")
        .join("bin")
        .join("opencode.exe");
    std::fs::create_dir_all(exe_entry.parent().unwrap()).unwrap();
    std::fs::write(&exe_entry, b"MZ").unwrap();

    let parsed = parse_npm_shim_entry(&shim).expect("should resolve .exe entry");
    assert_eq!(parsed, exe_entry);
}

#[cfg(windows)]
#[test]
fn rewrite_batch_shim_runs_exe_entry_directly() {
    let dir = fresh_dir("rewrite_exe");
    let shim = dir.join("opencode.cmd");
    std::fs::write(&shim, NPM_SHIM_CMD).unwrap();

    // 相邻 node.exe 存在也不应被选用——入口是 PE 二进制时必须直接运行。
    let node = dir.join("node.exe");
    std::fs::write(&node, b"").unwrap();

    let exe_entry = dir
        .join("node_modules")
        .join("opencode-ai")
        .join("bin")
        .join("opencode.exe");
    std::fs::create_dir_all(exe_entry.parent().unwrap()).unwrap();
    std::fs::write(&exe_entry, b"MZ").unwrap();

    let (command, out_args) = rewrite_windows_npm_shim(
        shim.to_string_lossy().into_owned(),
        vec!["hello prompt".to_string()],
    );

    // 直接运行 .exe，不经 node，参数原样透传。
    assert_eq!(command, exe_entry.to_string_lossy());
    assert_eq!(out_args, vec!["hello prompt".to_string()]);
}
