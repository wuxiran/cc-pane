use super::cleanup_session_mcp_configs;
#[cfg(windows)]
use super::env::{
    forward_wsl_env_vars, push_wsl_perf_env_exports, push_wsl_provider_env_unsets,
    push_wsl_provider_env_unsets_except, remove_wsl_env_forwarding,
};
#[cfg(windows)]
use super::host_probe::wsl_host_probe_bash_arg;
use super::host_probe::{wsl_host_probe_script, WslHostProbeCache};
use super::launch_script::render_wsl_launch_script;
use super::launch_target::wsl_launch_args_input;
#[cfg(windows)]
use super::launch_target::{resolve_wsl_launch_cwd, ResolvedWslLaunch};
#[cfg(windows)]
use super::mcp_config::wsl_claude_mcp_config_paths;
use super::mcp_config::{
    push_codex_ccpanes_mcp_overrides, push_wsl_codex_mcp_isolation_prelude,
    wsl_grok_mcp_register_command,
};
use super::native_cli::{
    detect_native_cli_missing, native_cli_install_hint, push_wsl_native_cli_resolution_prelude,
    WSL_NATIVE_CLI_MISSING_MARKER,
};
#[cfg(windows)]
use super::pi_state::{
    build_wsl_managed_pi_cleanup_prelude, build_wsl_managed_pi_cleanup_script,
    configure_managed_pi_wsl_state, WslManagedPiStateCleanup,
};
use super::scope::{
    parse_systemd_scope_probe, plan_wsl_scope, WslScopeProbeCache, WslSystemdScope,
    WSL_SCOPE_PROBE_NEGATIVE_TTL, WSL_SCOPE_PROBE_POSITIVE_TTL, WSL_SYSTEMD_PROBE_SCRIPT,
};
use super::skill_sync::build_wsl_codex_skill_link_prelude;
#[cfg(windows)]
use super::skill_sync::{
    build_wsl_pi_skill_sync_prelude, collect_wsl_codex_source_dirs, collect_wsl_pi_source_dirs,
};
#[cfg(windows)]
use super::windows_path_to_wsl;
#[cfg(windows)]
use crate::models::CliTool;
#[cfg(windows)]
use crate::services::default_skill_service::VERSION_FILE_NAME;
use cc_cli_adapters::CliProvider;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

fn unique_temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cc-panes-wsl-codex-{}-{}",
        name,
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn remove_dir(path: &Path) {
    let _ = fs::remove_dir_all(path);
}

fn grok_mcp_env() -> HashMap<String, String> {
    HashMap::from([
        ("CC_PANES_API_PORT".to_string(), "14300".to_string()),
        ("CC_PANES_API_TOKEN".to_string(), "tok-123".to_string()),
    ])
}

/// 标记行是 pty-wait 线程判定「原生 CLI 缺失」的唯一依据：必须独占一行、位于
/// 人类文案之前，且与 `detect_native_cli_missing` 的解析严格配对。
#[test]
fn native_cli_resolution_prelude_prints_machine_marker_before_human_text() {
    let mut parts = Vec::new();
    push_wsl_native_cli_resolution_prelude(&mut parts, "claude");
    let script = parts.join("\n");
    let marker_line = format!("echo \"{WSL_NATIVE_CLI_MISSING_MARKER} $CCPANES_CLI_NAME\" >&2");
    let marker_at = script.find(&marker_line).expect("marker echo present");
    let human_at = script
        .find("没有原生 Linux 版本")
        .expect("human text present");
    assert!(marker_at < human_at);
    assert!(script.contains("exit 127"));
}

#[test]
fn detect_native_cli_missing_matches_marker_line_only() {
    let tail = vec![
        "some earlier output".to_string(),
        format!("  {WSL_NATIVE_CLI_MISSING_MARKER} claude\r"),
        "[cc-panes] 'claude' 在该 WSL 发行版内没有原生 Linux 版本。".to_string(),
    ];
    assert_eq!(detect_native_cli_missing(&tail).as_deref(), Some("claude"));

    // 只有人类文案、没有标记行：不判定（文案会改、会被 ConPTY 折行）
    let human_only = vec!["[cc-panes] 'claude' 在该 WSL 发行版内没有原生 Linux 版本。".to_string()];
    assert_eq!(detect_native_cli_missing(&human_only), None);
    assert_eq!(detect_native_cli_missing(&[]), None);
    // 标记不在行首（被别的输出拼在同一行）不算
    let mid_line = vec![format!("prompt> {WSL_NATIVE_CLI_MISSING_MARKER} codex")];
    assert_eq!(detect_native_cli_missing(&mid_line), None);
}

#[test]
fn native_cli_install_hint_knows_official_packages_and_falls_back() {
    assert_eq!(
        native_cli_install_hint("claude"),
        "npm i -g @anthropic-ai/claude-code"
    );
    assert_eq!(native_cli_install_hint("codex"), "npm i -g @openai/codex");
    // xAI 官方包；`@vibe-kit/grok-cli` 是同名命令的第三方项目（docs/124）
    assert_eq!(
        native_cli_install_hint("grok"),
        "npm i -g @xai-official/grok"
    );
    assert!(native_cli_install_hint("kimi").contains("kimi"));
}

/// token 不进 argv（L2-6 / A5）：URL 只带 launchId，认证改 bearer_token_env_var。
#[test]
fn codex_ccpanes_mcp_overrides_keep_token_out_of_argv() {
    let mut args = Vec::new();
    push_codex_ccpanes_mcp_overrides(&mut args, "172.20.0.1", "14300", Some("proj-1"));
    let joined = args.join(" ");
    assert!(
        !joined.contains("token="),
        "argv must not carry the token: {joined}"
    );
    assert!(
        joined.contains("mcp_servers.ccpanes.url=\"http://172.20.0.1:14300/mcp?launchId=proj-1\"")
    );
    assert!(joined.contains("mcp_servers.ccpanes.bearer_token_env_var=\"CC_PANES_API_TOKEN\""));
    assert!(joined.contains("mcp_servers.ccpanes.enabled=true"));
    assert!(joined.contains("mcp_servers.ccpanes.enabled_tools="));

    let mut no_launch = Vec::new();
    push_codex_ccpanes_mcp_overrides(&mut no_launch, "127.0.0.1", "1", None);
    assert!(no_launch
        .iter()
        .any(|arg| arg == "mcp_servers.ccpanes.url=\"http://127.0.0.1:1/mcp\""));
}

#[test]
fn wsl_grok_mcp_register_uses_cli_subcommand_with_double_dash() {
    let command = wsl_grok_mcp_register_command(Some("172.20.0.1"), &grok_mcp_env()).unwrap();

    assert!(command.contains("mcp add ccpanes"));
    assert!(command.contains("-t http"));
    assert!(command.contains("-s user"));
    // `--` 不可省：grok mcp add 的 [ARGS]... 会吞掉后续内容（--help 明写）
    assert!(command.contains(" -- "));
    assert!(command.contains("http://172.20.0.1:14300/mcp?token=tok-123"));
    // 注册失败不得阻断会话启动
    assert!(command.ends_with("|| true"));
}

/// 经 wsl.exe argv 传递的脚本含 `$(...)` 会被静默搅坏（CLAUDE.md 的 argv 引号坑），
/// 且最险的形态是 exit 0 但输出坏数据——这条把「不含命令替换」钉成断言。
#[test]
fn wsl_grok_mcp_register_has_no_command_substitution() {
    let command = wsl_grok_mcp_register_command(Some("172.20.0.1"), &grok_mcp_env()).unwrap();

    assert!(!command.contains("$("));
    assert!(!command.contains('`'));
}

#[test]
fn wsl_grok_mcp_register_needs_complete_context() {
    // 缺 host / port / token 任一项都不能拼出半个 URL 去注册
    assert!(wsl_grok_mcp_register_command(None, &grok_mcp_env()).is_none());
    assert!(wsl_grok_mcp_register_command(Some("172.20.0.1"), &HashMap::new()).is_none());
    assert!(wsl_grok_mcp_register_command(
        Some("172.20.0.1"),
        &HashMap::from([("CC_PANES_API_PORT".to_string(), "14300".to_string())]),
    )
    .is_none());
}

/// 该命令引用 `$CCPANES_CLI_BIN`，必须排在 native CLI 解析前置块**之后**，
/// 否则变量未赋值、展开成空串——实现时踩过一次，用断言钉住顺序。
#[test]
fn wsl_grok_mcp_register_runs_after_cli_resolution() {
    let mut parts = Vec::new();
    push_wsl_native_cli_resolution_prelude(&mut parts, "grok");
    let resolution_end = parts.len();
    parts.push(wsl_grok_mcp_register_command(Some("172.20.0.1"), &grok_mcp_env()).unwrap());

    let script = parts.join("\n");
    let assign = script.find("CCPANES_CLI_BIN=").unwrap();
    let usage = script.find("mcp add ccpanes").unwrap();
    assert!(
        assign < usage,
        "register command must follow the resolution prelude"
    );
    assert!(resolution_end > 0);
}

/// 回归锁：WSL 启动参数与本机出自同一个适配器。prompt 不重复、YOLO 不丢。
#[test]
fn wsl_launch_args_pass_prompt_once_and_keep_yolo() {
    let registry = cc_cli_adapters::CliToolRegistry::with_builtin_adapters();
    let kimi = CliProvider {
        provider_type: "kimi".to_string(),
        api_key: Some("wsl-test-secret".to_string()),
        ..Default::default()
    };
    let model = HashMap::from([(
        cc_cli_adapters::MODEL_ID_OPTION.to_string(),
        serde_json::json!("kimi-for-coding"),
    )]);
    let none = HashMap::new();
    for (id, provider, options, expected) in [
        ("omp", None, &none, &["--yolo", "go"][..]),
        ("kimi", Some(&kimi), &model, &["--yolo", "go"]),
        ("kimi", None, &none, &["--yolo", "go"]),
        ("gemini", None, &none, &["--approval-mode=yolo", "go"]),
    ] {
        // 工作空间与项目同目录：不算多目录
        let mut input =
            wsl_launch_args_input("/home/u/app", Some("/home/u/app"), "/home/u/app", options);
        input.provider = provider;
        input.yolo_mode = true;
        input.initial_prompt = Some("go");
        let launch = cc_cli_adapters::launch_args::build_launch_args(
            registry.get(id).unwrap().as_ref(),
            "wsl-test",
            &input,
        )
        .unwrap();
        assert_eq!(launch.args, expected, "{id}");
    }
}

#[test]
fn wsl_workspace_launch_adds_the_project_dir() {
    let registry = cc_cli_adapters::CliToolRegistry::with_builtin_adapters();
    let none = HashMap::new();
    for id in ["claude", "kimi"] {
        let input = wsl_launch_args_input("/srv/ws/app", Some("/srv/ws"), "/srv/ws", &none);
        let launch = registry.get(id).unwrap().launch_args(&input).unwrap();
        assert_eq!(launch.args, ["--add-dir", "/srv/ws/app"], "{id}");
    }
}

/// 回归锁：WSL runtimeKind + Windows 数据目录时，写文件的路径与传给 CLI 的
/// `--mcp-config` 参数路径必须**各自**是正确形式（Windows / `/mnt/...`）。
/// 曾经的失效形态不是这里算错，而是参数被 Windows 版 CLI 消费（见下一个测试）。
#[test]
#[cfg(windows)]
fn wsl_claude_mcp_config_paths_returns_both_forms() {
    let session_id = "be317953-fd5f-4fd5-8732-69297a883c46";
    let data_dir = Path::new(r"C:\Users\tester\.cc-panes");

    let (file_name, windows_path, wsl_path) =
        wsl_claude_mcp_config_paths(data_dir, session_id).unwrap();

    assert_eq!(
        file_name,
        format!("wsl-claude-mcp-{}.json", session_id),
        "文件名必须带 wsl- 前缀，与本地 mcp-<id>.json 区分"
    );
    // 宿主侧：写文件用的必须是 Windows 路径
    assert_eq!(windows_path, data_dir.join(&file_name));
    // WSL 侧：传给 CLI 的必须是 /mnt/<drive>/... 且不含反斜杠
    assert_eq!(
        wsl_path,
        format!("/mnt/c/Users/tester/.cc-panes/{}", file_name)
    );
    assert!(!wsl_path.contains('\\'));
    // 两者不是同一个字符串——把任一形式喂给另一侧都会 "config file not found"
    assert_ne!(wsl_path, windows_path.to_string_lossy());
}

/// 会话 id 里的路径穿越字符必须在文件名层被过滤掉，不能逃出 data_dir。
#[test]
#[cfg(windows)]
fn wsl_claude_mcp_config_paths_sanitizes_session_id() {
    let data_dir = Path::new(r"C:\Users\tester\.cc-panes");
    let (file_name, windows_path, _) =
        wsl_claude_mcp_config_paths(data_dir, r"..\..\evil id").unwrap();
    assert_eq!(file_name, "wsl-claude-mcp-evilid.json");
    assert_eq!(windows_path.parent().unwrap(), data_dir);
}

#[test]
fn codex_workspace_slug_is_safe_for_link_names() {
    use super::workspace_injection::codex_workspace_slug;
    assert_eq!(codex_workspace_slug("ERP Workspace"), "erp-workspace");
    let chinese = codex_workspace_slug("化工平台");
    assert!(chinese.starts_with("u") && chinese.len() == 9, "{chinese}");
    assert_ne!(chinese, codex_workspace_slug("另一个工作空间"));
    assert_eq!(codex_workspace_slug("__a--b__"), "a-b");
}

/// 工作空间层进 WSL 的子集：只留 HTTP MCP、按 allowed 过滤；skill 目录翻成 /mnt 路径并建链接。
#[test]
#[cfg(windows)]
fn wsl_workspace_injection_keeps_http_only_and_translates_skill_dirs() {
    use super::WslWorkspaceInjection;
    let tmp = tempfile::TempDir::new().unwrap();
    let ws_root = tmp.path().join("skills");
    std::fs::create_dir_all(ws_root.join("skills").join("review")).unwrap();
    std::fs::write(ws_root.join("skills").join("review").join("SKILL.md"), "x").unwrap();
    std::fs::create_dir_all(ws_root.join("skills").join("no-skill-md")).unwrap();

    let mut servers = std::collections::BTreeMap::new();
    servers.insert(
        "docs".to_string(),
        serde_json::json!({ "type": "http", "url": "http://127.0.0.1:3100/mcp" }),
    );
    servers.insert(
        "local-stdio".to_string(),
        serde_json::json!({ "command": "npx", "args": [] }),
    );
    servers.insert(
        "blocked".to_string(),
        serde_json::json!({ "url": "http://x/mcp" }),
    );

    let builtin = tmp.path().join("builtin");
    let mounts = vec![
        builtin.to_string_lossy().into_owned(),
        ws_root.to_string_lossy().into_owned(),
    ];
    let injection = WslWorkspaceInjection::build(
        &servers,
        &["docs".to_string()],
        true,
        &mounts,
        Some(&ws_root),
        Some("ERP Workspace"),
    );
    assert_eq!(
        injection.mcp_http_servers,
        vec![("docs".to_string(), "http://127.0.0.1:3100/mcp".to_string())]
    );
    assert_eq!(injection.claude_plugin_dirs.len(), 2);
    assert!(injection.claude_plugin_dirs[0].starts_with("/mnt/"));
    assert_eq!(
        injection.codex_workspace_link_prefix.as_deref(),
        Some("ccpanes-ws-erp-workspace-")
    );
    assert_eq!(injection.codex_workspace_skills.len(), 1);
    assert_eq!(
        injection.codex_workspace_skills[0].0,
        "ccpanes-ws-erp-workspace-review"
    );
    assert!(injection.codex_workspace_skills[0]
        .1
        .ends_with("/skills/skills/review"));

    // 不隔离时 blocked 也放行；工作空间根没挂载时不建链接
    let open = WslWorkspaceInjection::build(
        &servers,
        &[],
        false,
        &mounts[..1],
        Some(&ws_root),
        Some("erp"),
    );
    assert_eq!(open.mcp_http_servers.len(), 2);
    assert!(open.codex_workspace_skills.is_empty());
}

#[test]
#[cfg(windows)]
fn codex_workspace_skill_link_prelude_only_touches_symlinks() {
    use super::skill_sync::build_wsl_codex_workspace_skill_link_prelude;
    let lines = build_wsl_codex_workspace_skill_link_prelude(
        "ccpanes-ws-erp-",
        &[(
            "ccpanes-ws-erp-review".to_string(),
            "/mnt/c/ws/skills/review".to_string(),
        )],
    );
    let script = lines.join("\n");
    assert!(script.contains("[ -L \"$CCPANES_WS_LINK\" ] && [ ! -e \"$CCPANES_WS_LINK\" ]"));
    assert!(script.contains("ln -sfn '/mnt/c/ws/skills/review'"));
    // 真实目录（非链接）存在时不覆盖
    assert!(script.contains("|| [ -L \"$CCPANES_WSL_CODEX_SKILLS\"/'ccpanes-ws-erp-review' ]"));
    assert!(!script.contains("rm -rf"));
}

/// UNC / verbatim 前缀也要能翻成 /mnt 形式（data_dir 可能是 `\\?\C:\...`）。
#[test]
#[cfg(windows)]
fn windows_path_to_wsl_handles_verbatim_prefix() {
    assert_eq!(
        windows_path_to_wsl(Path::new(r"\\?\D:\04_workspace_rust\cc-book")).unwrap(),
        "/mnt/d/04_workspace_rust/cc-book"
    );
    assert_eq!(windows_path_to_wsl(Path::new(r"C:\")).unwrap(), "/mnt/c");
    // 非盘符路径（UNC 主机名等）无法翻译 → None，调用方报错而不是拼出垃圾路径
    assert!(windows_path_to_wsl(Path::new(r"\\wsl.localhost\Ubuntu\home")).is_none());
}

/// WSL 启动必须解析到**原生 Linux** CLI：PATH interop 会把 Windows 的 npm shim
/// （`exec .../claude.exe`）带进 WSL，它以 Windows 进程运行会把 `/mnt/c/...`
/// 参数解析成 `D:\mnt\c\...`，启动即失败且错误信息不提 WSL。
#[test]
fn native_cli_resolution_prelude_rejects_windows_executables() {
    let mut parts = Vec::new();
    push_wsl_native_cli_resolution_prelude(&mut parts, "claude");
    let script = parts.join("\n");

    assert!(script.contains("CCPANES_CLI_NAME='claude'"));
    // 枚举 PATH 上的全部候选，而不是只取第一个
    assert!(script.contains(r#"type -pa "$CCPANES_CLI_NAME""#));
    // ELF 魔数放行必须排在后缀判定之前：claude 的原生 Linux 二进制就叫 claude.exe
    let elf_at = script
        .find("7f454c46*) return 1")
        .expect("ELF 放行分支缺失");
    let suffix_at = script
        .find("*.exe|*.EXE|*.cmd|*.CMD|*.bat|*.BAT")
        .expect("后缀拒绝分支缺失");
    assert!(elf_at < suffix_at, "ELF 魔数判定必须压过 .exe 后缀判定");
    // 其余两条排除信号：PE 头 / /mnt 下 exec 一个 .exe 的 shim
    assert!(script.contains("4d5a*) return 0"));
    assert!(script.contains(r"\.(exe|cmd|bat)"));
    // 一个候选都不剩 → 显式失败，绝不静默回退到 Windows 版
    assert!(script.contains("exit 127"));
    assert!(script.contains("CCPANES_CLI_REJECTED"));
}

#[test]
fn native_cli_resolution_prelude_escapes_command_name() {
    let mut parts = Vec::new();
    push_wsl_native_cli_resolution_prelude(&mut parts, "cursor-agent");
    assert!(parts[0].starts_with("CCPANES_CLI_NAME='cursor-agent'\n"));
}

#[test]
#[cfg(windows)]
fn launch_cwd_override_translates_paths_without_rewriting_identity() {
    assert_eq!(
        resolve_wsl_launch_cwd(r"D:\repo with space", "Ubuntu").unwrap(),
        "/mnt/d/repo with space"
    );
    assert_eq!(
        resolve_wsl_launch_cwd(r"\\wsl.localhost\Ubuntu\home\u\repo", "Ubuntu").unwrap(),
        "/home/u/repo"
    );
    assert_eq!(
        resolve_wsl_launch_cwd("/tmp/has'quote$(literal)", "Ubuntu").unwrap(),
        "/tmp/has'quote$(literal)"
    );
    for bad in [
        "",
        "~/repo",
        "relative",
        "D:relative",
        "//server/share",
        "\n/tmp",
        r"\\wsl$\Debian\tmp",
    ] {
        assert!(resolve_wsl_launch_cwd(bad, "Ubuntu").is_err(), "{bad}");
    }
    let mut wsl = ResolvedWslLaunch {
        wsl_path: PathBuf::from("wsl.exe"),
        distro: "Ubuntu".into(),
        remote_path: "/project".into(),
        workspace_remote_path: Some("/workspace".into()),
        launch_cwd: None,
        windows_host: None,
        scope_prefix: Vec::new(),
        scope_outcome: None,
        scope_summary: None,
    };
    assert_eq!(wsl.cli_cwd(), "/workspace");
    assert_eq!(wsl.project_cwd(), "/project"); // Codex already used project -C.
    wsl.launch_cwd = Some("/worktree".into());
    assert_eq!(
        wsl.launch_cwd_host_path().as_deref(),
        Some(r"\\wsl.localhost\Ubuntu\worktree")
    );
    assert_eq!(wsl.cli_cwd(), "/worktree");
    assert_eq!(wsl.project_cwd(), "/worktree");
    assert_eq!(wsl.remote_path, "/project");
    assert_eq!(wsl.workspace_remote_path.as_deref(), Some("/workspace"));
}

#[test]
fn cleanup_session_mcp_configs_retires_claude_and_removes_own_launch_artifacts() {
    let dir = unique_temp_dir("mcp-cleanup");
    let sid = "11111111-aaaa-bbbb-cccc-222222222222";
    let other = "33333333-dddd-eeee-ffff-444444444444";
    for name in [
        format!("mcp-{}.json", sid),
        format!("wsl-claude-mcp-{}.json", sid),
        format!("mcp-{}.json", other),
        format!("wsl-claude-mcp-{}.json", other),
        "mcp-orchestrator.json".to_string(),
    ] {
        fs::write(dir.join(name), "{}").unwrap();
    }
    fs::create_dir_all(dir.join("wsl-launch")).unwrap();
    fs::write(
        dir.join("wsl-launch").join(format!("claude-{sid}.sh")),
        "secret",
    )
    .unwrap();
    fs::write(
        dir.join("wsl-launch").join(format!("codex-{other}.sh")),
        "other",
    )
    .unwrap();
    let kimi_configs = dir.join("cli-adapters").join("kimi").join("configs");
    fs::create_dir_all(&kimi_configs).unwrap();
    fs::write(kimi_configs.join(format!("{sid}.json")), "secret").unwrap();
    let opencode_session = dir.join("cli-adapters").join("opencode").join(sid);
    fs::create_dir_all(&opencode_session).unwrap();
    fs::write(opencode_session.join("opencode.json"), "secret").unwrap();

    cleanup_session_mcp_configs(&dir, sid);

    assert!(dir.join(format!("mcp-{}.json", sid)).exists());
    assert!(dir.join(format!("mcp-{}.json.retired", sid)).exists());
    assert!(dir.join(format!("wsl-claude-mcp-{}.json", sid)).exists());
    assert!(dir
        .join(format!("wsl-claude-mcp-{}.json.retired", sid))
        .exists());
    assert!(dir.join(format!("mcp-{}.json", other)).exists());
    assert!(dir.join(format!("wsl-claude-mcp-{}.json", other)).exists());
    assert!(dir.join("mcp-orchestrator.json").exists());
    assert!(!dir
        .join("wsl-launch")
        .join(format!("claude-{sid}.sh"))
        .exists());
    assert!(dir
        .join("wsl-launch")
        .join(format!("codex-{other}.sh"))
        .exists());
    assert!(!kimi_configs.join(format!("{sid}.json")).exists());
    assert!(!opencode_session.exists());
    remove_dir(&dir);
}

#[cfg(windows)]
#[test]
fn wsl_provider_conflicts_are_unset_only_for_managed_mode() {
    let mut native = Vec::new();
    push_wsl_provider_env_unsets(&mut native, crate::models::CliTool::Claude, false);
    assert!(native.is_empty());

    let mut managed = Vec::new();
    push_wsl_provider_env_unsets(&mut managed, crate::models::CliTool::Claude, true);
    assert!(managed
        .iter()
        .any(|line| line == "unset CLAUDE_CODE_USE_BEDROCK"));
    assert!(!managed.iter().any(|line| line.contains("test-secret")));
}

#[cfg(windows)]
#[test]
fn pi_managed_env_uses_wslenv_and_preserves_the_selected_key() {
    let mut env = HashMap::from([
        (
            "WSLENV".to_string(),
            "CC_PANES_CLI_TOOL:OPENAI_API_KEY/p:OPENAI_BASE_URL/u".to_string(),
        ),
        (
            "OPENAI_API_KEY".to_string(),
            "wsl-managed-secret".to_string(),
        ),
    ]);
    let forwarded = vec!["OPENAI_API_KEY".to_string()];

    remove_wsl_env_forwarding(
        &mut env,
        crate::services::managed_provider_conflict_env_keys(CliTool::Pi),
    );
    forward_wsl_env_vars(&mut env, &forwarded);

    let wslenv = env.get("WSLENV").expect("WSLENV is set");
    assert_eq!(wslenv, "CC_PANES_CLI_TOOL:OPENAI_API_KEY/u");
    assert!(!wslenv.contains("wsl-managed-secret"));

    let mut script = Vec::new();
    push_wsl_provider_env_unsets_except(&mut script, CliTool::Pi, true, &forwarded);
    assert!(!script.iter().any(|line| line == "unset OPENAI_API_KEY"));
    assert!(script.iter().any(|line| line == "unset CODEX_API_KEY"));
    assert!(!render_wsl_launch_script(&script).contains("wsl-managed-secret"));
}

#[test]
fn cleanup_session_mcp_configs_ignores_empty_or_hostile_session_id() {
    let dir = unique_temp_dir("mcp-cleanup-hostile");
    // 全部字符被 sanitize 过滤 → 空文件名，直接返回不动任何文件
    cleanup_session_mcp_configs(&dir, "../..");
    cleanup_session_mcp_configs(&dir, "");
    remove_dir(&dir);
}

#[test]
fn systemd_probe_parsing_covers_available_missing_offline_and_timeout() {
    assert!(!WSL_SYSTEMD_PROBE_SCRIPT.contains("$("));
    assert_eq!(
        parse_systemd_scope_probe(Some("running")),
        WslSystemdScope::Available
    );
    assert_eq!(
        parse_systemd_scope_probe(Some("degraded\n")),
        WslSystemdScope::Available
    );
    assert_eq!(
        parse_systemd_scope_probe(Some("ccpanes-no-systemd")),
        WslSystemdScope::NoSystemd
    );
    assert_eq!(
        parse_systemd_scope_probe(Some("offline\nccpanes-offline")),
        WslSystemdScope::NoUserManager
    );
    assert_eq!(
        parse_systemd_scope_probe(Some("ccpanes-offline")),
        WslSystemdScope::NoUserManager
    );
    assert_eq!(
        parse_systemd_scope_probe(Some("")),
        WslSystemdScope::NoUserManager
    );
    assert!(matches!(
        parse_systemd_scope_probe(None),
        WslSystemdScope::Error(_)
    ));
    assert!(WslSystemdScope::NoSystemd
        .degraded_reason()
        .starts_with("no systemd user manager"));
}

/// argv 三态：关 → 无前缀；可用 → systemd-run；不可用 → nice + Degraded。
#[test]
fn wsl_scope_plan_three_states_only_prefix_argv() {
    let off = plan_wsl_scope(
        false,
        Some(&WslSystemdScope::Available),
        "1a2b3c4d-x",
        20,
        25,
    );
    assert!(off.prefix.is_empty());
    assert!(off.outcome.is_none());

    let on = plan_wsl_scope(
        true,
        Some(&WslSystemdScope::Available),
        "1a2b3c4d-x",
        20,
        25,
    );
    assert_eq!(
        on.prefix,
        vec![
            "systemd-run",
            "--user",
            "--scope",
            "-q",
            "--unit=ccpanes-1a2b3c4d",
            "-p",
            "CPUWeight=20",
            "-p",
            "MemoryHigh=25%",
            "--",
        ]
    );
    assert_eq!(on.outcome, Some(crate::models::PolicyOutcome::Applied));
    assert_eq!(
        on.applied_summary.as_deref(),
        Some("CPUWeight=20, MemoryHigh=25%")
    );

    // 默认 0 = 不设 MemoryHigh：argv 里没有它，摘要只报 CPUWeight。
    let default_memory = plan_wsl_scope(true, Some(&WslSystemdScope::Available), "s", 20, 0);
    assert_eq!(
        default_memory.prefix,
        vec![
            "systemd-run",
            "--user",
            "--scope",
            "-q",
            "--unit=ccpanes-s",
            "-p",
            "CPUWeight=20",
            "--",
        ]
    );
    assert_eq!(
        default_memory.applied_summary.as_deref(),
        Some("CPUWeight=20")
    );

    let degraded = plan_wsl_scope(true, Some(&WslSystemdScope::NoUserManager), "s", 20, 25);
    assert_eq!(degraded.prefix, vec!["nice", "-n", "10"]);
    assert!(degraded.applied_summary.is_none());
    match degraded.outcome {
        Some(crate::models::PolicyOutcome::Degraded { reason }) => {
            assert!(reason.starts_with("no systemd user manager"), "{reason}")
        }
        other => panic!("expected degraded, got {other:?}"),
    }
    // 探测缺席（None）按不可用处理，绝不默认 systemd-run。
    let unknown = plan_wsl_scope(true, None, "s", 0, 500);
    assert_eq!(unknown.prefix[0], "nice");
    // 越界参数钳位而不是拒绝。
    let clamped = plan_wsl_scope(true, Some(&WslSystemdScope::Available), "s", 0, 500);
    assert!(clamped.prefix.contains(&"CPUWeight=1".to_string()));
    assert!(clamped.prefix.contains(&"MemoryHigh=90%".to_string()));
}

/// 负结果 60 s 后重探，正结果 10 min 内复用。
#[test]
fn scope_probe_cache_negative_ttl_is_short_and_positive_ttl_is_long() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let cache = WslScopeProbeCache::new();
    let calls = AtomicUsize::new(0);
    let t0 = std::time::Instant::now();
    let probe_offline = || {
        calls.fetch_add(1, Ordering::SeqCst);
        WslSystemdScope::NoUserManager
    };
    assert_eq!(
        cache.get_or_probe_at("Ubuntu", t0, probe_offline),
        WslSystemdScope::NoUserManager
    );
    // 59 s：仍在负 TTL 内，不重探
    cache.get_or_probe_at(
        "Ubuntu",
        t0 + std::time::Duration::from_secs(59),
        probe_offline,
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // 刚过负 TTL：重探，这次可用
    let after_neg = t0 + WSL_SCOPE_PROBE_NEGATIVE_TTL;
    let probe_ok = || {
        calls.fetch_add(1, Ordering::SeqCst);
        WslSystemdScope::Available
    };
    assert_eq!(
        cache.get_or_probe_at("Ubuntu", after_neg, probe_ok),
        WslSystemdScope::Available
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    // 正 TTL 内（9 min）复用；别的发行版各自缓存
    cache.get_or_probe_at(
        "Ubuntu",
        after_neg + std::time::Duration::from_secs(540),
        probe_ok,
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    cache.get_or_probe_at("Debian", after_neg, probe_ok);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    // 过了正 TTL 重探
    cache.get_or_probe_at("Ubuntu", after_neg + WSL_SCOPE_PROBE_POSITIVE_TTL, probe_ok);
    assert_eq!(calls.load(Ordering::SeqCst), 4);
}

#[test]
fn probe_cache_hit_skips_second_probe() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let cache = WslHostProbeCache::new();
    let calls = AtomicUsize::new(0);
    let ttl = std::time::Duration::from_secs(60);

    let first = cache.get_or_probe("Ubuntu", 8080, ttl, || {
        calls.fetch_add(1, Ordering::SeqCst);
        Some("172.20.0.1".to_string())
    });
    let second = cache.get_or_probe("Ubuntu", 8080, ttl, || {
        calls.fetch_add(1, Ordering::SeqCst);
        Some("should-not-run".to_string())
    });

    assert_eq!(first.as_deref(), Some("172.20.0.1"));
    assert_eq!(second.as_deref(), Some("172.20.0.1"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn probe_cache_does_not_cache_failure() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let cache = WslHostProbeCache::new();
    let calls = AtomicUsize::new(0);
    let ttl = std::time::Duration::from_secs(60);

    let first = cache.get_or_probe("Ubuntu", 8080, ttl, || {
        calls.fetch_add(1, Ordering::SeqCst);
        None
    });
    let second = cache.get_or_probe("Ubuntu", 8080, ttl, || {
        calls.fetch_add(1, Ordering::SeqCst);
        Some("172.20.0.1".to_string())
    });

    assert_eq!(first, None);
    assert_eq!(second.as_deref(), Some("172.20.0.1"));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn probe_cache_expires_after_ttl_and_keys_by_distro_port() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let cache = WslHostProbeCache::new();
    let calls = AtomicUsize::new(0);

    // TTL 为零：写入即过期，下一次必须重探
    let zero_ttl = std::time::Duration::ZERO;
    cache.get_or_probe("Ubuntu", 8080, zero_ttl, || {
        calls.fetch_add(1, Ordering::SeqCst);
        Some("a".to_string())
    });
    cache.get_or_probe("Ubuntu", 8080, zero_ttl, || {
        calls.fetch_add(1, Ordering::SeqCst);
        Some("b".to_string())
    });
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    // 不同 port 是不同 key
    let ttl = std::time::Duration::from_secs(60);
    cache.get_or_probe("Ubuntu", 9090, ttl, || {
        calls.fetch_add(1, Ordering::SeqCst);
        Some("c".to_string())
    });
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[test]
fn wsl_host_probe_script_covers_loopback_gateway_and_nameserver() {
    let script = wsl_host_probe_script();
    // 候选顺序：回环（mirrored）→ 默认网关（NAT）→ resolv.conf nameserver。
    assert!(script.contains("127.0.0.1"));
    assert!(script.contains("ip route show default"));
    assert!(script.contains("/etc/resolv.conf"));
    // 校验的是本 orchestrator 独有的 /api/health 载荷，非裸 TCP。
    assert!(script.contains("/api/health"));
    assert!(script.contains(r#""status""#));
    // 逐候选带 1s 超时兜底，避免黑洞候选阻塞。
    assert!(script.contains("timeout 1"));
}

#[cfg(windows)]
#[test]
fn wsl_host_probe_bash_arg_base64_round_trips_to_script() {
    use base64::Engine as _;
    let arg = wsl_host_probe_bash_arg(61012);
    assert!(arg.ends_with("| base64 -d | bash -s 61012"));
    let encoded = arg
        .strip_prefix("echo ")
        .and_then(|rest| rest.split_once(' ').map(|(b64, _)| b64))
        .expect("base64 blob");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .expect("valid base64");
    assert_eq!(
        String::from_utf8(decoded).expect("utf8"),
        wsl_host_probe_script()
    );
    // 命令参数只含 base64 安全字符 + 管道/空格，无引号 → 不受 wsl.exe 引号解析影响。
    assert!(!arg.contains('\'') && !arg.contains('"'));
}

#[test]
fn codex_mcp_isolation_prelude_no_longer_isolates_home_and_disables_unlisted() {
    let mut commands = Vec::new();

    push_wsl_codex_mcp_isolation_prelude(&mut commands, true, &["allowedserver".to_string()]);
    let script = render_wsl_launch_script(&commands);

    // 去隔离：不再 export 隔离 CODEX_HOME、不再 rm -rf、不再 sanitize 拷 config。
    assert!(!script.contains("export CODEX_HOME=\"$HOME/.cache/cc-panes/codex-home"));
    assert!(!script.contains("rm -rf \"$CODEX_HOME\""));
    assert!(!script.contains("(mcp_servers|plugins|marketplaces)"));
    // 改为：初始化禁用变量 + 枚举真实 config 对非 allowed server 追加 -c enabled=false。
    assert!(script.contains("CCPANES_CODEX_MCP_DISABLE=\"\""));
    assert!(script.contains("CCPANES_CODEX_REAL_HOME=\"${CODEX_HOME:-$HOME/.codex}\""));
    assert!(script.contains("mcp_servers.$CCPANES_MCP_NAME.enabled=false"));
    // allowed 名单写入 shell（含传入的 allowedserver + 隐式 ccpanes）。
    assert!(script.contains("allowedserver"));
    assert!(script.contains("ccpanes"));
}

#[test]
fn codex_mcp_isolation_prelude_disabled_only_inits_empty_var() {
    let mut commands = Vec::new();
    push_wsl_codex_mcp_isolation_prelude(&mut commands, false, &[]);
    let script = render_wsl_launch_script(&commands);
    // 未开隔离：只初始化空变量，不枚举、不禁用。
    assert!(script.contains("CCPANES_CODEX_MCP_DISABLE=\"\""));
    assert!(!script.contains("mcp_servers.$CCPANES_MCP_NAME.enabled=false"));
}

#[test]
fn render_wsl_launch_script_keeps_each_command_on_its_own_line() {
    let script = render_wsl_launch_script(&[
        "export TOKEN='secret'".to_string(),
        "exec codex '-C' '/mnt/d/repo'".to_string(),
    ]);

    assert!(script.contains("umask 077"));
    assert!(script.contains("chmod 600 \"$0\""));

    assert_eq!(
        script,
        "#!/usr/bin/env bash\nset -e\numask 077\nchmod 600 \"$0\" 2>/dev/null || true\ncase \"${LC_ALL:-${LANG:-}}\" in *[Uu][Tt][Ff]-8|*[Uu][Tt][Ff]8) ;; *) export LC_ALL=C.UTF-8 LANG=C.UTF-8 ;; esac\nexport TOKEN='secret'\nexec codex '-C' '/mnt/d/repo'\n"
    );
}

#[test]
#[cfg(windows)]
fn collect_wsl_codex_source_dirs_filters_to_bundled_dirs() {
    let root = unique_temp_dir("codex-source");
    fs::write(root.join(VERSION_FILE_NAME), "1.0.0").unwrap();
    fs::create_dir_all(root.join("ccpanes-launch-task")).unwrap();
    fs::write(root.join("ccpanes-launch-task").join("SKILL.md"), "body").unwrap();
    fs::create_dir_all(root.join("user-skill")).unwrap();
    fs::write(root.join("user-skill").join("SKILL.md"), "body").unwrap();

    let dirs = collect_wsl_codex_source_dirs(&root).unwrap();
    assert_eq!(dirs, vec!["ccpanes-launch-task"]);
    remove_dir(&root);
}

#[test]
#[cfg(windows)]
fn collect_wsl_pi_source_dirs_filters_to_bundled_dirs() {
    let root = unique_temp_dir("pi-source");
    fs::write(root.join(VERSION_FILE_NAME), "1.0.0").unwrap();
    fs::create_dir_all(root.join("ccpanes-launch-task")).unwrap();
    fs::write(root.join("ccpanes-launch-task").join("SKILL.md"), "body").unwrap();
    fs::create_dir_all(root.join("user-skill")).unwrap();
    fs::write(root.join("user-skill").join("SKILL.md"), "body").unwrap();

    let dirs = collect_wsl_pi_source_dirs(&root).unwrap();
    assert_eq!(dirs, vec!["ccpanes-launch-task"]);
    remove_dir(&root);
}

/// docs/110 批 4：Codex 内置 skill 在 WSL 里改为符号链接，不再拷贝。
#[test]
fn build_wsl_codex_skill_link_prelude_links_instead_of_copying() {
    let commands = build_wsl_codex_skill_link_prelude(
        "/mnt/c/Users/test/.cc-panes/skills/builtin/managed",
        &[String::from("ccpanes-launch-task")],
    );
    let script = commands.join("\n");
    assert!(script.contains("${CODEX_HOME:-$HOME/.codex}/skills"));
    assert!(script.contains(
        "ln -s \"$CCPANES_WSL_CODEX_SRC\"/'ccpanes-launch-task' \"$CCPANES_WSL_CODEX_LINK\""
    ));
    assert!(!script.contains("cp "), "no copies any more:\n{script}");
    assert!(!script.contains("find "));
    // 用户同名真实目录（不在清单里）不动：只在链接 / 不存在 / 我们的旧拷贝时重建
    assert!(script.contains("if [ -L \"$CCPANES_WSL_CODEX_LINK\" ] || [ ! -e \"$CCPANES_WSL_CODEX_LINK\" ] || [ \"$CCPANES_WSL_CODEX_OURS\" = 1 ]"));
    // 旧拷贝留下的版本戳删掉，清单写回
    assert!(script.contains("rm -f -- \"$CCPANES_WSL_CODEX_DST\"/"));
    assert!(script.contains(
        "printf '%s' \"$CCPANES_WSL_CODEX_EXPECTED\" > \"$CCPANES_WSL_CODEX_MANAGED_LIST\""
    ));
}

/// W8：门控 skill 关掉后要从 WSL 侧消失——只删「上次清单里有、本次期望集里没有」且带
/// ccpanes- 前缀的条目。
#[test]
fn build_wsl_codex_skill_link_prelude_removes_only_previously_managed_dirs() {
    let commands = build_wsl_codex_skill_link_prelude(
        "/mnt/c/src",
        &[
            String::from("ccpanes-heavy-run"),
            String::from("ccpanes-launch-task"),
        ],
    );
    let script = commands.join("\n");
    assert!(script.contains("CCPANES_WSL_CODEX_EXPECTED='ccpanes-heavy-run ccpanes-launch-task'"));
    assert!(script.contains(".ccpanes-managed-skills"));
    let remove_line = commands
        .iter()
        .find(|line| line.starts_with("for ccpanes_dir"))
        .expect("delete branch");
    assert!(remove_line.contains("$CCPANES_WSL_CODEX_PREVIOUS"));
    assert!(remove_line.contains("case \"$ccpanes_dir\" in ccpanes-*)"));
    assert!(remove_line.contains("*\" $ccpanes_dir \"*) ;;"));
}

/// 生成的前置块在真 shell 里跑一遍：旧拷贝换成链接、用户自建目录不动、关掉的 skill 消失。
#[cfg(unix)]
#[test]
fn build_wsl_codex_skill_link_prelude_runs_in_a_real_shell() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("src");
    let home = root.path().join("codex");
    let dst = home.join("skills");
    for name in ["ccpanes-a", "ccpanes-b"] {
        fs::create_dir_all(src.join(name)).unwrap();
        fs::write(src.join(name).join("SKILL.md"), name).unwrap();
    }
    // 上次的拷贝：ccpanes-a（仍期望）、ccpanes-old（已关掉）；用户自建 ccpanes-b 真实目录
    for name in ["ccpanes-a", "ccpanes-old", "ccpanes-b"] {
        fs::create_dir_all(dst.join(name)).unwrap();
        fs::write(dst.join(name).join("SKILL.md"), "stale").unwrap();
    }
    fs::write(dst.join(".ccpanes-managed-skills"), "ccpanes-a ccpanes-old").unwrap();
    fs::write(dst.join(VERSION_FILE_NAME_FOR_TEST), "1").unwrap();
    let commands = build_wsl_codex_skill_link_prelude(
        &src.to_string_lossy(),
        &[String::from("ccpanes-a"), String::from("ccpanes-b")],
    );
    let status = std::process::Command::new("bash")
        .arg("-c")
        .arg(commands.join("\n"))
        .env("CODEX_HOME", &home)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(fs::symlink_metadata(dst.join("ccpanes-a"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        fs::read_to_string(dst.join("ccpanes-a").join("SKILL.md")).unwrap(),
        "ccpanes-a"
    );
    assert!(!dst.join("ccpanes-old").exists());
    // 用户的真实目录不在清单里：不动
    assert!(!fs::symlink_metadata(dst.join("ccpanes-b"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(!dst.join(VERSION_FILE_NAME_FOR_TEST).exists());
    assert_eq!(
        fs::read_to_string(dst.join(".ccpanes-managed-skills")).unwrap(),
        "ccpanes-a ccpanes-b"
    );
    // 再跑一次是幂等的
    let status = std::process::Command::new("bash")
        .arg("-c")
        .arg(commands.join("\n"))
        .env("CODEX_HOME", &home)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(fs::symlink_metadata(dst.join("ccpanes-a"))
        .unwrap()
        .file_type()
        .is_symlink());
}

#[cfg(unix)]
const VERSION_FILE_NAME_FOR_TEST: &str = crate::services::default_skill_service::VERSION_FILE_NAME;

#[test]
#[cfg(windows)]
fn build_wsl_pi_skill_sync_prelude_targets_effective_pi_root_without_recursive_cleanup() {
    let commands = build_wsl_pi_skill_sync_prelude(
        "/mnt/c/Users/test/.pi/agent/skills",
        &[String::from("ccpanes-launch-task")],
        cc_cli_adapters::PI_AGENT_HOME_DIR,
    );

    assert!(commands
        .iter()
        .any(|line: &String| line.contains("${PI_CODING_AGENT_DIR:-$HOME/.pi/agent}")));
    assert!(commands
        .iter()
        .any(|line: &String| line.contains("CCPANES_WSL_PI_ROOT#~/")));
    assert!(!commands
        .iter()
        .any(|line: &String| line.contains("find \"$CCPANES_WSL_PI_DST\"")));
    assert!(
        commands
            .iter()
            .any(|line: &String| line
                .contains("mkdir -p \"$CCPANES_WSL_PI_DST/ccpanes-launch-task\""))
    );
    assert!(commands
        .iter()
        .any(|line: &String| line
            .contains("cp \"$CCPANES_WSL_PI_SRC/ccpanes-launch-task/SKILL.md\"")));
    assert!(commands.iter().any(|line: &String| line
        .contains("cp \"$CCPANES_WSL_PI_SRC/$CCPANES_WSL_DEFAULT_SKILLS_VERSION_FILE\"")));
}

#[test]
#[cfg(windows)]
fn managed_pi_wsl_state_uses_stable_session_root_and_safe_cleanup_target() {
    let mut env = HashMap::new();
    configure_managed_pi_wsl_state(
        &mut env,
        "session/with unsafe components",
        cc_cli_adapters::PI_MANAGED_STATE_DIR_NAME,
        cc_cli_adapters::PI_AGENT_HOME_DIR,
    );

    assert_eq!(
        env.get(cc_cli_adapters::PI_CODING_AGENT_SESSION_DIR_ENV)
            .map(String::as_str),
        Some("~/.pi/agent/sessions/ccpanes-managed")
    );
    let state_dir = env
        .get(cc_cli_adapters::PI_CODING_AGENT_DIR_ENV)
        .expect("managed Pi agent root");
    assert!(state_dir.starts_with("~/.cc-panes/pi-managed/runs/session-"));

    let cleanup = build_wsl_managed_pi_cleanup_prelude(
        "session/with unsafe components",
        cc_cli_adapters::PI_MANAGED_STATE_DIR_NAME,
    );
    let script = render_wsl_launch_script(&cleanup);
    assert!(script.contains("trap 'CCPANES_WSL_PI_EXIT=$?"));
    assert!(script.contains("rm -rf -- \"$CCPANES_WSL_PI_MANAGED_ROOT\""));
    assert!(script.contains("[ ! -L \"$HOME/.cc-panes\" ]"));
    assert!(!script.contains("session/with unsafe components"));
}

#[test]
#[cfg(windows)]
fn managed_omp_wsl_state_targets_omp_roots_exclusively() {
    let mut env = HashMap::new();
    configure_managed_pi_wsl_state(
        &mut env,
        "omp-wsl-state",
        cc_cli_adapters::OMP_MANAGED_STATE_DIR_NAME,
        cc_cli_adapters::OMP_AGENT_HOME_DIR,
    );

    let state_dir = env
        .get(cc_cli_adapters::PI_CODING_AGENT_DIR_ENV)
        .expect("managed omp agent root");
    assert!(state_dir.starts_with("~/.cc-panes/omp-managed/runs/session-"));
    assert!(!state_dir.contains("pi-managed"));
    assert_eq!(
        env.get(cc_cli_adapters::PI_CODING_AGENT_SESSION_DIR_ENV)
            .map(String::as_str),
        Some("~/.omp/agent/sessions/ccpanes-managed")
    );

    let prelude = build_wsl_managed_pi_cleanup_prelude(
        "omp-wsl-state",
        cc_cli_adapters::OMP_MANAGED_STATE_DIR_NAME,
    );
    let script = render_wsl_launch_script(&prelude);
    assert!(script.contains("$HOME/.cc-panes/omp-managed/runs"));
    assert!(!script.contains("pi-managed"));
}

#[test]
#[cfg(windows)]
fn forced_wsl_pi_cleanup_uses_a_safe_stdin_script_descriptor() {
    let session_id = "session/with unsafe components";
    let state_key = cc_cli_adapters::pi_managed_state_key(session_id);
    let cleanup = WslManagedPiStateCleanup::new(
        &ResolvedWslLaunch {
            wsl_path: PathBuf::from(r"C:\Windows\System32\wsl.exe"),
            distro: "Ubuntu".to_string(),
            remote_path: "/workspace/project".to_string(),
            workspace_remote_path: None,
            launch_cwd: None,
            windows_host: None,
            scope_prefix: Vec::new(),
            scope_outcome: None,
            scope_summary: None,
        },
        session_id,
        cc_cli_adapters::PI_MANAGED_STATE_DIR_NAME,
    );
    let mut captured = None;

    let ran = cleanup.cleanup_with(|wsl_path, distro, script| {
        captured = Some((
            wsl_path.to_path_buf(),
            distro.to_string(),
            script.to_string(),
        ));
        true
    });

    assert!(ran);
    let (wsl_path, distro, script) = captured.expect("cleanup invocation");
    assert_eq!(wsl_path, PathBuf::from(r"C:\Windows\System32\wsl.exe"));
    assert_eq!(distro, "Ubuntu");
    assert!(script.contains("$HOME/.cc-panes/pi-managed/runs"));
    assert!(script.contains(&state_key));
    assert!(script.contains("rm -rf -- \"$CCPANES_WSL_PI_MANAGED_ROOT\""));
    assert!(script.contains("[ -L \"$HOME/.cc-panes\" ]"));
    assert!(!script.contains(session_id));
    assert!(build_wsl_managed_pi_cleanup_script(
        "session-../../outside",
        cc_cli_adapters::PI_MANAGED_STATE_DIR_NAME
    )
    .is_none());
}

/// WSL 脚本里的并行度导出：只有五个非路径键，`${K:-v}` 让登录 profile 的值优先；
/// `RIPGREP_CONFIG_PATH` 只走 WSLENV `/p`，不进脚本。
#[cfg(windows)]
#[test]
fn wsl_perf_env_exports_cover_portable_keys_only() {
    let plan = crate::utils::perf_env::plan_perf_env(
        &crate::models::settings::PerformanceSettings::default(),
        16,
        Some(std::path::PathBuf::from(r"C:\data\runtime\rgrc")),
    );
    let mut env_vars = HashMap::new();
    crate::utils::perf_env::apply_perf_env_with(&mut env_vars, &plan, |_| false);

    let mut remote_parts = Vec::new();
    push_wsl_perf_env_exports(&mut remote_parts, &env_vars);

    assert_eq!(remote_parts.len(), 5);
    assert!(remote_parts.contains(&"export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-'8'}".to_string()));
    assert!(remote_parts.contains(&"export MAKEFLAGS=${MAKEFLAGS:-'-j8'}".to_string()));
    assert!(!remote_parts
        .iter()
        .any(|part| part.contains("RIPGREP_CONFIG_PATH")));

    let mut none = Vec::new();
    push_wsl_perf_env_exports(&mut none, &HashMap::new());
    assert!(none.is_empty());
}
