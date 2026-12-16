//! docs/124 discovery：每个 CLI 声明的用户级 Skills / MCP 位置与解析。
//!
//! 主目录变量是进程级状态，所以改环境变量的断言全部放在同一个用例里。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use cc_cli_adapters::discovery::{UserMcpConfig, UserMcpServer};
use cc_cli_adapters::CliToolRegistry;

const HOME_VARS: [&str; 10] = [
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "GEMINI_CLI_HOME",
    "KIMI_CODE_HOME",
    "XDG_CONFIG_HOME",
    "OPENCODE_CONFIG_DIR",
    "GROK_HOME",
    "PI_CODING_AGENT_DIR",
    "JCODE_HOME",
    "FREEHAND_HOME",
];

fn mcp_paths(registry: &CliToolRegistry) -> BTreeMap<String, Vec<PathBuf>> {
    let (configs, _) = registry.user_mcp_configs(Path::new("/ccpanes-data"));
    configs
        .into_iter()
        .map(|(id, config)| (id, config.paths))
        .collect()
}

#[test]
fn locations_default_to_home_and_follow_each_cli_home_variable() {
    for name in HOME_VARS {
        std::env::remove_var(name);
    }
    std::env::remove_var("PI_CONFIG_DIR");
    let registry = CliToolRegistry::with_builtin_adapters();
    let home = dirs::home_dir().expect("home");

    let skills: BTreeMap<_, _> = registry.user_skills_dirs().into_iter().collect();
    let expected: BTreeMap<String, PathBuf> = [
        ("claude", ".claude/skills"),
        ("codex", ".codex/skills"),
        ("gemini", ".gemini/skills"),
        ("kimi", ".kimi-code/skills"),
        ("opencode", ".config/opencode/skills"),
        ("cursor", ".cursor/skills"),
        ("grok", ".grok/skills"),
        ("pi", ".pi/agent/skills"),
        ("omp", ".omp/agent/skills"),
        ("jcode", ".jcode/skills"),
        ("antigravity", ".gemini/config/skills"),
        ("kiro", ".kiro/skills"),
        ("fx", ".fx/skills"),
        ("muse", ".config/muse/skills"),
        ("freehand", ".freehand/skills"),
    ]
    .map(|(id, rel)| (id.to_string(), home.join(rel)))
    .into();
    assert_eq!(skills, expected);

    let mcp = mcp_paths(&registry);
    // 优先级最高（列在最后）的那个文件
    let last = |id: &str| mcp[id].last().unwrap().clone();
    for (id, rel) in [
        ("claude", ".claude.json"),
        ("codex", ".codex/config.toml"),
        ("gemini", ".gemini/settings.json"),
        ("kimi", ".kimi-code/mcp.json"),
        ("cursor", ".cursor/mcp.json"),
        ("grok", ".grok/config.toml"),
        ("omp", ".omp/agent/mcp.json"),
        ("jcode", ".jcode/mcp.json"),
        ("antigravity", ".gemini/config/mcp_config.json"),
        ("kiro", ".kiro/settings/mcp.json"),
        ("fx", ".fx/mcp.json"),
        ("muse", ".config/muse/settings.json"),
        ("freehand", ".freehand/config.json"),
    ] {
        assert_eq!(last(id), home.join(rel), "{id}");
    }
    assert!(mcp["opencode"].contains(&home.join(".config/opencode/opencode.json")));
    let (_, unsupported) = registry.user_mcp_configs(Path::new("/ccpanes-data"));
    assert_eq!(unsupported, vec!["pi"]);

    std::env::set_var("PI_CONFIG_DIR", ".omp-alt");
    let alt: BTreeMap<_, _> = registry.user_skills_dirs().into_iter().collect();
    std::env::remove_var("PI_CONFIG_DIR");
    assert_eq!(alt["omp"], home.join(".omp-alt/agent/skills"));
    assert_eq!(alt["pi"], home.join(".pi/agent/skills"));

    for name in HOME_VARS {
        std::env::set_var(name, Path::new("/moved").join(name));
    }
    let skills: BTreeMap<_, _> = registry.user_skills_dirs().into_iter().collect();
    let mcp = mcp_paths(&registry);
    for name in HOME_VARS {
        std::env::remove_var(name);
    }
    let moved = |rel: &str| Path::new("/moved").join(rel);
    for (id, skills_rel, mcp_rel) in [
        (
            "claude",
            "CLAUDE_CONFIG_DIR/skills",
            "CLAUDE_CONFIG_DIR/.claude.json",
        ),
        ("codex", "CODEX_HOME/skills", "CODEX_HOME/config.toml"),
        (
            "gemini",
            "GEMINI_CLI_HOME/.gemini/skills",
            "GEMINI_CLI_HOME/.gemini/settings.json",
        ),
        ("kimi", "KIMI_CODE_HOME/skills", "KIMI_CODE_HOME/mcp.json"),
        (
            "opencode",
            "XDG_CONFIG_HOME/opencode/skills",
            "OPENCODE_CONFIG_DIR/opencode.jsonc",
        ),
        ("grok", "GROK_HOME/skills", "GROK_HOME/config.toml"),
        (
            "omp",
            "PI_CODING_AGENT_DIR/skills",
            "PI_CODING_AGENT_DIR/mcp.json",
        ),
        ("jcode", "JCODE_HOME/skills", "JCODE_HOME/mcp.json"),
        (
            "muse",
            "XDG_CONFIG_HOME/muse/skills",
            "XDG_CONFIG_HOME/muse/settings.json",
        ),
        (
            "freehand",
            "FREEHAND_HOME/skills",
            "FREEHAND_HOME/config.json",
        ),
    ] {
        assert_eq!(skills[id], moved(skills_rel), "{id} skills");
        assert_eq!(mcp[id].last().unwrap(), &moved(mcp_rel), "{id} mcp");
    }
    assert_eq!(skills["pi"], moved("PI_CODING_AGENT_DIR/skills"));
}

fn config(id: &str, data_dir: &Path) -> UserMcpConfig {
    CliToolRegistry::with_builtin_adapters()
        .get(id)
        .unwrap()
        .user_mcp_config(data_dir)
        .unwrap()
}

fn parse(id: &str, content: &str) -> Vec<UserMcpServer> {
    let mut servers = (config(id, Path::new("/ccpanes-data")).parse)(content).unwrap();
    servers.sort_by(|a, b| a.name.cmp(&b.name));
    servers
}

/// (name, transport, url, command + args, env 键, 请求头键)
type Row = (String, String, String, String, String, String);

fn rows(servers: &[UserMcpServer]) -> Vec<Row> {
    let keys = |map: &BTreeMap<String, String>| map.keys().cloned().collect::<Vec<_>>().join(",");
    servers
        .iter()
        .map(|server| {
            let command = server.command.iter().chain(&server.args);
            (
                server.name.clone(),
                server.transport.clone(),
                server.url.clone().unwrap_or_default(),
                command.cloned().collect::<Vec<_>>().join(" "),
                keys(&server.env),
                keys(&server.headers),
            )
        })
        .collect()
}

fn row(name: &str, transport: &str, url: &str, command: &str, env: &str, headers: &str) -> Row {
    [name, transport, url, command, env, headers]
        .map(str::to_string)
        .into()
}

const URL: &str = "https://h/mcp";

#[test]
fn claude_shaped_configs_are_parsed() {
    let content = r#"{"mcpServers":{
        "a":{"command":"npx","args":["-y","x"],"env":{"K":"v"}},
        "b":{"type":"http","url":"https://h/mcp","headers":{"Authorization":"s"}},
        "c":{"url":"https://h/mcp"}
    }}"#;
    for id in [
        "claude",
        "kimi",
        "cursor",
        "omp",
        "jcode",
        "kiro",
        "fx",
        "antigravity",
    ] {
        assert_eq!(
            rows(&parse(id, content)),
            vec![
                row("a", "stdio", "", "npx -y x", "K", ""),
                row("b", "http", URL, "", "", "Authorization"),
                row("c", "http", URL, "", "", ""),
            ],
            "{id}"
        );
        assert!(parse(id, "{}").is_empty() && parse(id, "").is_empty());
    }
}

#[test]
fn per_cli_dialects_are_parsed() {
    assert_eq!(
        rows(&parse(
            "codex",
            "since = 2026-01-01\n[mcp_servers.a]\ncommand = \"c\"\nargs = [\"1\"]\n\
             [mcp_servers.a.env]\nK = \"v\"\n\
             [mcp_servers.b]\nurl = \"https://h/mcp\"\nhttp_headers = { X = \"s\" }\n"
        )),
        vec![
            row("a", "stdio", "", "c 1", "K", ""),
            row("b", "http", URL, "", "", "X")
        ]
    );
    assert_eq!(
        rows(&parse(
            "grok",
            "[mcp_servers.b]\nurl = \"https://h/mcp\"\nheaders = { X = \"s\" }\n"
        )),
        vec![row("b", "http", URL, "", "", "X")]
    );
    // Gemini：httpUrl 优先于 url；只有 url 时是 SSE；settings.json 允许注释
    assert_eq!(
        rows(&parse(
            "gemini",
            r#"{ // comment
            "mcpServers":{"a":{"httpUrl":"https://h/mcp","url":"https://other"},
                          "b":{"url":"https://h/mcp"},}}"#
        )),
        vec![
            row("a", "http", URL, "", "", ""),
            row("b", "sse", URL, "", "", "")
        ]
    );
    // Kimi / jcode：显式 SSE；jcode 的顶层键也可以是 servers
    assert_eq!(
        parse(
            "kimi",
            r#"{"mcpServers":{"a":{"transport":"sse","url":"https://h/mcp"}}}"#
        )[0]
        .transport,
        "sse"
    );
    assert_eq!(
        rows(&parse(
            "jcode",
            r#"{"servers":{"a":{"type":"sse","url":"https://h/mcp"}}}"#
        )),
        vec![row("a", "sse", URL, "", "", "")]
    );
    assert_eq!(
        rows(&parse(
            "antigravity",
            r#"{"mcpServers":{"a":{"serverUrl":"https://h/mcp","headers":{"X":"s"}}}}"#
        )),
        vec![row("a", "http", URL, "", "", "X")]
    );
    // fx：command 可以是数组，旧文件用 mcp 键
    assert_eq!(
        rows(&parse(
            "fx",
            r#"{"mcp":{"a":{"type":"stdio","command":["npx","-y","x"]}}}"#
        )),
        vec![row("a", "stdio", "", "npx -y x", "", "")]
    );
    for id in ["muse", "freehand"] {
        assert_eq!(
            rows(&parse(
                id,
                r#"{"mcp_servers":{"a":{"transport":"stdio","command":"c","args":[]},
                    "b":{"transport":"streamable_http","url":"https://h/mcp"}}}"#
            )),
            vec![
                row("a", "stdio", "", "c", "", ""),
                row("b", "http", URL, "", "", "")
            ],
            "{id}"
        );
    }
}

#[test]
fn opencode_reads_both_schemas_and_skips_partial_overrides() {
    let expected = vec![
        row("a", "stdio", "", "npx -y x", "K", ""),
        row("b", "http", URL, "", "", "X"),
    ];
    let entries = r#""a":{"type":"local","command":["npx","-y","x"],"environment":{"K":"v"}},
        "b":{"type":"remote","url":"https://h/mcp","headers":{"X":"s"}},
        "off":{"enabled":false}"#;
    assert_eq!(
        rows(&parse("opencode", &format!("{{\"mcp\":{{{entries}}}}}"))),
        expected
    );
    assert_eq!(
        rows(&parse(
            "opencode",
            &format!("{{\"mcp\":{{\"servers\":{{{entries}}}}}}}")
        )),
        expected
    );
}

#[test]
fn later_files_win_and_errors_never_carry_file_content() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, content: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        path
    };
    let mut omp = config("omp", dir.path());
    omp.paths = vec![
        write("low.json", r#"{"mcpServers":{"a":{"command":"old"}}}"#),
        dir.path().join("missing.json"),
        write("high.json", r#"{"mcpServers":{"a":{"command":"new"}}}"#),
    ];
    let (servers, errors) = omp.read();
    assert!(errors.is_empty());
    assert_eq!(rows(&servers), vec![row("a", "stdio", "", "new", "", "")]);

    let mut codex = config("codex", dir.path());
    codex.paths = vec![write(
        "bad.toml",
        "[mcp_servers.a.env]\nTOKEN = \"s3cret\" oops\n",
    )];
    let (servers, errors) = codex.read();
    assert!(servers.is_empty());
    assert_eq!(errors.len(), 1);
    assert!(!errors[0].contains("s3cret"), "{}", errors[0]);

    let debug = format!(
        "{:?}",
        parse(
            "claude",
            r#"{"mcpServers":{"a":{"url":"https://h/?k=s3cret","env":{"T":"s3cret"},"headers":{"H":"s3cret"}}}}"#
        )
    );
    assert!(!debug.contains("s3cret"), "{debug}");
}

/// agy 的全局文件 CC-Panes 也会写：按收据扣掉自己的条目，只留用户的。
#[test]
fn antigravity_entries_written_by_ccpanes_are_not_reported_as_the_users() {
    use cc_cli_adapters::antigravity_mcp::{receipt_path, sync_global};
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let path = config("antigravity", &data_dir).paths[0].clone();
    let file = dir.path().join("mcp_config.json");
    std::fs::write(&file, r#"{"mcpServers":{"mine":{"command":"m"}}}"#).unwrap();
    // 收据按真实配置路径定位，文件内容写在临时目录：不碰用户的 ~/.gemini
    let desired = BTreeMap::from([("shared".to_string(), serde_json::json!({"command": "s"}))]);
    sync_global(&file, &receipt_path(&data_dir, &path), &desired).unwrap();

    let mut config = config("antigravity", &data_dir);
    config.paths = vec![file.clone()];
    let names: Vec<_> = config.read().0.into_iter().map(|item| item.name).collect();
    assert_eq!(names, vec!["mine"]);
}
