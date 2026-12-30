//! 诚实守卫（docs/110 §4.3）：`InjectionProfile` 声明支持的每一项，都必须能在
//! `build_command` 产出的 argv / env / 写出（或改动）的文件里找到证据。
//!
//! 「UI 说可用、实际收不到」从此进不了主干：给某个 CLI 的描述加一项支持，却没接上
//! 注入逻辑，这里会直接失败。声明为 None / false 的项不强求证据。
//!
//! 独立的集成测试二进制（独立进程），因此可以安全地把 HOME / CODEX_HOME / GROK_HOME
//! 等指到每个 CLI 各自的临时目录——cursor / grok / pi 原生模式会写用户级文件。
//! 只在 Unix 上跑：Windows 的 `dirs::home_dir()` 不读环境变量，测试会写进真实用户目录。
#![cfg(unix)]

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use cc_cli_adapters::{
    CliAdapterContext, CliToolRegistry, InjectionProfile, McpChannel, McpIsolation, McpTransport,
    RemoteMcpSpec, SkillMount,
};
use serde_json::json;

/// 本文件内的测试共享进程级环境变量，必须串行。
static ENV_LOCK: Mutex<()> = Mutex::new(());

const TOKEN: &str = "guard-token-7f3a";
const LAUNCH_ID: &str = "guard-launch-91c2";
const SHARED_BRIDGE_URL: &str = "http://127.0.0.1:41901/mcp/shared-bridge";
const SHARED_BRIDGE_CMD: &str = "shared-bridge-cmd";
const REMOTE_HTTP_URL: &str = "https://remote-http.guard.example/mcp";
const REMOTE_AUTH_URL: &str = "https://remote-auth.guard.example/mcp";
const REMOTE_HEADER_VALUE: &str = "remote-header-secret-55";
const REMOTE_SSE_URL: &str = "https://remote-sse.guard.example/sse";
const WS_STDIO_CMD: &str = "ws-stdio-cmd";
const WS_HTTP_URL: &str = "https://ws-http.guard.example/mcp";
const USER_ONLY_SERVER: &str = "guard-user-only";
const USER_ONLY_CMD: &str = "guard-user-only-cmd";
const SYSTEM_PROMPT_MARKER: &str = "guard-session-prompt-marker";
const SKILL_BODY_MARKER: &str = "guard-skill-body-marker";

struct Sandbox {
    _root: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    project: PathBuf,
    skill_mount: String,
    proxy_cmd: String,
}

impl Sandbox {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let data = root.path().join("data");
        let project = root.path().join("project");
        let skill_mount = root.path().join("guard-skill-mount");
        for dir in [&home, &data, &project, &skill_mount] {
            fs::create_dir_all(dir).unwrap();
        }
        seed_skill_mount(&skill_mount);
        let proxy_cmd = root.path().join("bin").join("guard-cc-panes-ctl");
        seed_user_configs(&home);
        seed_antigravity_trust(&home, &project);
        // SAFETY 等价：edition 2021 的 set_var 是安全函数；ENV_LOCK 保证本二进制内串行。
        std::env::set_var("HOME", &home);
        std::env::set_var("CODEX_HOME", home.join(".codex"));
        std::env::set_var("GROK_HOME", home.join(".grok"));
        std::env::set_var("XDG_CONFIG_HOME", home.join(".config"));
        for key in [
            "OPENCODE_CONFIG",
            "OPENCODE_TUI_CONFIG",
            "PI_CODING_AGENT_DIR",
            "PI_CODING_AGENT_SESSION_DIR",
            "CLAUDE_CONFIG_DIR",
        ] {
            std::env::remove_var(key);
        }
        Self {
            _root: root,
            home,
            data,
            project,
            skill_mount: skill_mount.to_string_lossy().into_owned(),
            proxy_cmd: proxy_cmd.to_string_lossy().into_owned(),
        }
    }

    fn roots(&self) -> [&Path; 3] {
        [&self.home, &self.data, &self.project]
    }
}

/// 挂载根是 Claude 插件布局（与 `<data>/skills/builtin` 一致）：清单 + `skills/<name>/SKILL.md`。
fn seed_skill_mount(root: &Path) {
    let skill = root.join("skills").join("guard-skill");
    fs::create_dir_all(&skill).unwrap();
    fs::create_dir_all(root.join(".claude-plugin")).unwrap();
    fs::write(
        root.join(".claude-plugin").join("plugin.json"),
        "{\"name\":\"guard\"}",
    )
    .unwrap();
    let body = format!("---\nname: guard-skill\ndescription: guard\n---\n{SKILL_BODY_MARKER}\n");
    fs::write(skill.join("SKILL.md"), body).unwrap();
}

/// 用户自己的 MCP（只存在于用户配置里）：完整隔离的证据见 [`has_full_isolation_evidence`]。
fn seed_user_configs(home: &Path) {
    let user_entry = json!({ "mcpServers": { USER_ONLY_SERVER: { "command": USER_ONLY_CMD } } });
    let opencode_entry =
        json!({ "mcp": { USER_ONLY_SERVER: { "type": "local", "command": [USER_ONLY_CMD] } } });
    let toml_entry = format!("[mcp_servers.{USER_ONLY_SERVER}]\ncommand = \"{USER_ONLY_CMD}\"\n");
    let writes: [(PathBuf, String); 6] = [
        (home.join(".claude.json"), user_entry.to_string()),
        (
            home.join(".cursor").join("mcp.json"),
            user_entry.to_string(),
        ),
        (home.join(".codex").join("config.toml"), toml_entry.clone()),
        (home.join(".grok").join("config.toml"), toml_entry),
        (
            home.join(".gemini").join("settings.json"),
            user_entry.to_string(),
        ),
        (
            home.join(".config").join("opencode").join("opencode.json"),
            opencode_entry.to_string(),
        ),
    ];
    for (path, content) in writes {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

/// agy 只在启动目录已被用户信任时才挂 staging（docs/122「编排启动」）。
fn seed_antigravity_trust(home: &Path, project: &Path) {
    let settings = home.join(".gemini/antigravity-cli/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(
        settings,
        json!({ "trustedWorkspaces": [project] }).to_string(),
    )
    .unwrap();
}

fn full_context(sandbox: &Sandbox, cli_id: &str, use_proxy: bool) -> CliAdapterContext {
    let mut adapter_options = HashMap::new();
    if use_proxy {
        adapter_options.insert("mcpProxyEnabled".to_string(), json!(true));
        adapter_options.insert("mcpProxyCommand".to_string(), json!(sandbox.proxy_cmd));
    }
    let shared_mcp_urls = HashMap::from([
        ("shared-bridge".to_string(), SHARED_BRIDGE_URL.to_string()),
        ("remote-http".to_string(), REMOTE_HTTP_URL.to_string()),
        ("remote-auth".to_string(), REMOTE_AUTH_URL.to_string()),
        ("remote-sse".to_string(), REMOTE_SSE_URL.to_string()),
    ]);
    let remote = |transport: &str, headers: BTreeMap<String, String>| RemoteMcpSpec {
        transport: transport.to_string(),
        headers,
    };
    let shared_mcp_remote = BTreeMap::from([
        ("remote-http".to_string(), remote("http", BTreeMap::new())),
        (
            "remote-auth".to_string(),
            remote(
                "http",
                BTreeMap::from([("X-Guard-Key".to_string(), REMOTE_HEADER_VALUE.to_string())]),
            ),
        ),
        ("remote-sse".to_string(), remote("sse", BTreeMap::new())),
    ]);
    let workspace_mcp_servers = BTreeMap::from([
        (
            "ws-stdio".to_string(),
            json!({ "command": WS_STDIO_CMD, "args": [], "env": {} }),
        ),
        (
            "ws-http".to_string(),
            json!({ "type": "http", "url": WS_HTTP_URL }),
        ),
    ]);
    let allowed_mcp_server_ids = ["ccpanes", "shared-bridge", "remote-http", "remote-auth"]
        .into_iter()
        .chain(["remote-sse", "ws-stdio", "ws-http"])
        .map(str::to_string)
        .collect();
    CliAdapterContext {
        session_id: format!("guard-session-{cli_id}"),
        project_path: sandbox.project.to_string_lossy().into_owned(),
        workspace_path: None,
        provider: None,
        executable_override: Some(format!("/ccpanes-guard/bin/{cli_id}")),
        adapter_options,
        resume_id: None,
        issued_session_id: None,
        skip_mcp: false,
        skip_ccpanes_mcp: false,
        yolo_mode: false,
        append_system_prompt: Some(SYSTEM_PROMPT_MARKER.to_string()),
        initial_prompt: None,
        orchestrator_port: Some(41900),
        orchestrator_token: Some(TOKEN.to_string()),
        launch_id: Some(LAUNCH_ID.to_string()),
        data_dir: sandbox.data.clone(),
        shared_mcp_urls,
        shared_mcp_stdio: BTreeMap::from([(
            "shared-bridge".to_string(),
            json!({ "command": SHARED_BRIDGE_CMD, "args": [], "env": {} }),
        )]),
        shared_mcp_remote,
        hub_covered_mcp_servers: Vec::new(),
        allowed_mcp_server_ids,
        disable_unlisted_mcp_servers: true,
        skill_mount_paths: vec![sandbox.skill_mount.clone()],
        workspace_mcp_servers,
    }
}

fn snapshot(roots: &[&Path]) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if let Ok(bytes) = fs::read(&path) {
                out.insert(path, bytes);
            }
        }
    }
    let mut out = BTreeMap::new();
    for root in roots {
        walk(root, &mut out);
    }
    out
}

/// 一次 build_command 的全部输出：argv + env + 新写 / 改动过的文件内容。
fn build_corpus(registry: &CliToolRegistry, cli_id: &str, ctx: &CliAdapterContext) -> String {
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let sandbox_roots = [
        Path::new(&ctx.project_path),
        ctx.data_dir.as_path(),
        home.as_path(),
    ];
    let before = snapshot(&sandbox_roots);
    let adapter = registry.get(cli_id).expect("registered adapter");
    let result = adapter
        .build_command(ctx)
        .unwrap_or_else(|error| panic!("{cli_id}: build_command failed: {error:#}"));
    let mut corpus = result.args.join("\n");
    for (key, value) in &result.env_inject {
        corpus.push_str(&format!("\n{key}={value}"));
    }
    for (path, bytes) in snapshot(&sandbox_roots) {
        if before.get(&path) != Some(&bytes) {
            corpus.push_str(&format!("\n--- {}\n", path.display()));
            corpus.push_str(&String::from_utf8_lossy(&bytes));
        }
    }
    corpus
}

fn expect(failures: &mut Vec<String>, cli: &str, claim: &str, ok: bool) {
    if !ok {
        failures.push(format!(
            "{cli}: declares {claim} but no evidence in argv/env/files"
        ));
    }
}

fn check_http_pass(
    failures: &mut Vec<String>,
    cli: &str,
    p: &InjectionProfile,
    corpus: &str,
    project: &Path,
) {
    let mcp = &p.mcp;
    // 用户级文件 + ctl 代理（antigravity）：全局文件被所有会话共享，只写代理条目、不写 token，
    // 证据由代理轮（check_proxy_pass）给出。
    let proxy_only = mcp.ccpanes == McpChannel::UserFile && mcp.ctl_proxy;
    if !matches!(mcp.ccpanes, McpChannel::None | McpChannel::StdioProxy) && !proxy_only {
        expect(failures, cli, "ccpanes MCP", corpus.contains(TOKEN));
    }
    if mcp.shared && mcp.supports_transport(McpTransport::StdioBridge) {
        let ok = corpus.contains(SHARED_BRIDGE_URL) || corpus.contains(SHARED_BRIDGE_CMD);
        expect(failures, cli, "shared stdio-bridge MCP", ok);
    }
    if mcp.shared && mcp.supports_transport(McpTransport::Http) {
        expect(
            failures,
            cli,
            "remote http MCP",
            corpus.contains(REMOTE_HTTP_URL),
        );
    }
    if mcp.shared && mcp.supports_transport(McpTransport::Sse) {
        expect(
            failures,
            cli,
            "remote sse MCP",
            corpus.contains(REMOTE_SSE_URL),
        );
    }
    if mcp.shared && mcp.remote_headers {
        let ok = corpus.contains(REMOTE_HEADER_VALUE);
        expect(failures, cli, "remote MCP headers", ok);
    }
    if mcp.workspace {
        let ok = corpus.contains(WS_STDIO_CMD) || corpus.contains(WS_HTTP_URL);
        expect(failures, cli, "workspace-layer MCP", ok);
    }
    if mcp.isolation == McpIsolation::Full {
        let ok = has_full_isolation_evidence(corpus);
        expect(failures, cli, "full MCP isolation", ok);
    }
    if p.skills.mount == SkillMount::ProjectFile {
        // 项目级技能目录（Codex，docs/110 §7 #1）：argv 里出现路径不算数（codex 0.169.0
        // 会忽略指向别处的 `skills.config`），必须真的在测试项目的 `.agents/skills/` 里
        // 落下可读到正文的链接。
        // Codex 读 `.agents/skills`，Grok 1.0.x 读 `.grok/skills`，Freehand 读 `.freehand/skills`
        // （各链各的，不互相当成用户内容）。
        let skill = cc_cli_adapters::project_skills::project_skills_dir_for(project, cli)
            .join("guard-skill");
        let linked = fs::symlink_metadata(&skill).is_ok_and(|meta| meta.file_type().is_symlink())
            && fs::read_to_string(skill.join("SKILL.md"))
                .is_ok_and(|body| body.contains(SKILL_BODY_MARKER));
        let header = format!("--- {}", skill.join("SKILL.md").display());
        let ok = linked && corpus.contains(&header);
        expect(failures, cli, "project skill links", ok);
    } else if p.skills.mount != SkillMount::None {
        // 直接传挂载路径，或传每会话 staging（其中链接到挂载里的技能正文）。
        let lines: Vec<&str> = corpus.lines().collect();
        let staging_passed = lines
            .windows(2)
            .any(|pair| pair[0].starts_with("--") && pair[1].contains("skill-staging"));
        let staged = staging_passed && corpus.contains(SKILL_BODY_MARKER);
        let ok = corpus.contains("guard-skill-mount") || staged;
        expect(failures, cli, "skill mount", ok);
    }
    if p.skills.prompt_fallback {
        let ok = corpus.contains(SYSTEM_PROMPT_MARKER);
        expect(failures, cli, "skill prompt fallback", ok);
    }
}

/// 完整隔离（docs/110 批 3）：用户自己配置的 server 的命令不能出现在会话里，并且下面三种
/// 机制之一可见——
/// - 逐个禁用：提到了它（Codex `-c mcp_servers.<x>.enabled=false`、OpenCode
///   `OPENCODE_CONFIG_CONTENT` 的 `enabled:false`）；
/// - 只用给定配置：`--strict-mcp-config`（Claude）；
/// - 按次白名单：`--allowed-mcp-server-names` 且名单里没有它（Gemini）。
fn has_full_isolation_evidence(corpus: &str) -> bool {
    if corpus.contains(USER_ONLY_CMD) {
        return false;
    }
    let lines: Vec<&str> = corpus.lines().collect();
    let strict = lines.contains(&"--strict-mcp-config");
    let allowlist = lines.windows(2).any(|pair| {
        pair[0] == "--allowed-mcp-server-names"
            && !pair[1].split(',').any(|name| name == USER_ONLY_SERVER)
    });
    strict || allowlist || corpus.contains(USER_ONLY_SERVER)
}

/// 不隔离时不能有隔离参数（否则用户自己的 server 会被误挡）。
#[test]
fn isolation_flags_only_appear_when_isolating() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let registry = CliToolRegistry::with_builtin_adapters();
    let mut failures = Vec::new();
    for (cli, _) in registry.injection_profiles() {
        let sandbox = Sandbox::new();
        let mut ctx = full_context(&sandbox, &cli, false);
        ctx.disable_unlisted_mcp_servers = false;
        let corpus = build_corpus(&registry, &cli, &ctx);
        for marker in [
            "--strict-mcp-config",
            "--allowed-mcp-server-names",
            "OPENCODE_CONFIG_CONTENT=",
        ] {
            if corpus.lines().any(|line| line.starts_with(marker)) {
                failures.push(format!("{cli}: {marker} without isolation"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn check_proxy_pass(failures: &mut Vec<String>, cli: &str, corpus: &str) {
    expect(
        failures,
        cli,
        "ctl stdio proxy",
        corpus.contains("guard-cc-panes-ctl"),
    );
}

/// 本会话的 launchId 能到达 ccpanes：URL 里直接带、代理参数直接带，或者（共享文件不能带
/// 每会话身份时）文件里是占位符 / ctl 代理、真实值经本次进程的 `CC_PANES_LAUNCH_ID` 注入。
fn has_launch_identity(corpus: &str) -> bool {
    let env = format!("CC_PANES_LAUNCH_ID={LAUNCH_ID}");
    let via_env = corpus.contains(&env)
        && (corpus.contains("CC_PANES_LAUNCH_ID}") || corpus.contains("guard-cc-panes-ctl"));
    corpus.contains(&format!("launchId={LAUNCH_ID}"))
        || corpus.contains(&format!("--launch-id\n{LAUNCH_ID}"))
        || via_env
}

#[test]
fn every_declared_injection_has_evidence() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let registry = CliToolRegistry::with_builtin_adapters();
    let profiles = registry.injection_profiles();
    assert_eq!(profiles.len(), 15, "new CLI? add it to the honesty guard");
    let mut failures = Vec::new();
    for (cli, profile) in &profiles {
        let sandbox = Sandbox::new();
        let corpus = build_corpus(&registry, cli, &full_context(&sandbox, cli, false));
        check_http_pass(&mut failures, cli, profile, &corpus, &sandbox.project);
        assert!(sandbox.roots().iter().all(|root| root.exists()));
        let mut identity = has_launch_identity(&corpus);

        if profile.mcp.ctl_proxy {
            let sandbox = Sandbox::new();
            let corpus = build_corpus(&registry, cli, &full_context(&sandbox, cli, true));
            check_proxy_pass(&mut failures, cli, &corpus);
            identity |= has_launch_identity(&corpus);
        }
        if profile.mcp.launch_identity && profile.mcp.ccpanes != McpChannel::None {
            expect(&mut failures, cli, "launch identity", identity);
        }
    }
    assert!(
        failures.is_empty(),
        "honesty guard:\n{}",
        failures.join("\n")
    );
}

/// docs/110 批 0：启动档关掉 ccpanes 自身 MCP，不再连带关掉共享与工作空间层。
#[test]
fn skip_ccpanes_mcp_keeps_shared_and_workspace_layers() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let registry = CliToolRegistry::with_builtin_adapters();
    let mut failures = Vec::new();
    for (cli, profile) in registry.injection_profiles() {
        if profile.mcp.ccpanes == McpChannel::None {
            continue;
        }
        for use_proxy in [false, true] {
            let sandbox = Sandbox::new();
            let mut ctx = full_context(&sandbox, &cli, use_proxy);
            ctx.skip_ccpanes_mcp = true;
            let corpus = build_corpus(&registry, &cli, &ctx);
            if corpus.contains(TOKEN) || corpus.contains("guard-cc-panes-ctl") {
                failures.push(format!("{cli} (proxy={use_proxy}): ccpanes still injected"));
            }
            if profile.mcp.shared {
                let ok = corpus.contains(SHARED_BRIDGE_URL) || corpus.contains(SHARED_BRIDGE_CMD);
                if !ok {
                    failures.push(format!("{cli} (proxy={use_proxy}): shared MCP dropped"));
                }
            }
            if profile.mcp.workspace {
                let ok = corpus.contains(WS_STDIO_CMD) || corpus.contains(WS_HTTP_URL);
                if !ok {
                    failures.push(format!("{cli} (proxy={use_proxy}): workspace MCP dropped"));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "skip_ccpanes_mcp:\n{}",
        failures.join("\n")
    );
}

/// WSL / SSH 不经 adapter，这里拿不到证据：`native_mcp_entries` 只允许 WSL 的 Claude 声明，
/// 证据由 cc-panes-core 的 `wsl_claude_mcp_tests.rs` 给出。新 CLI 要声明，先把那边接上。
#[test]
fn native_remote_runtime_entries_are_only_declared_for_wsl_claude() {
    for (cli, profile) in CliToolRegistry::with_builtin_adapters().injection_profiles() {
        assert!(!profile.runtimes.ssh.native_mcp_entries, "{cli}");
        assert_eq!(
            profile.runtimes.wsl.native_mcp_entries,
            cli == "claude",
            "{cli}"
        );
    }
}
