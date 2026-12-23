use super::*;
use cc_cli_adapters::{CliAdapterContext, CliProvider, CliToolRegistry};

fn server(name: &str, url: &str) -> ExtraMcpServer {
    ExtraMcpServer {
        name: name.to_string(),
        url: url.to_string(),
        headers: BTreeMap::new(),
    }
}

fn with_header(mut server: ExtraMcpServer, name: &str, value: &str) -> ExtraMcpServer {
    server.headers.insert(name.to_string(), value.to_string());
    server
}

fn names(servers: &[ExtraMcpServer]) -> Vec<&str> {
    servers.iter().map(|s| s.name.as_str()).collect()
}

fn no_existing() -> HashSet<String> {
    HashSet::new()
}

#[test]
fn accepts_well_formed_servers() {
    let accepted = validate_extra_mcp_servers(
        &[
            with_header(
                server("ccpanes-mac", "http://192.168.1.2:4000/mcp"),
                "Authorization",
                "Bearer x",
            ),
            server("a_1", "https://example.com/mcp?x=1"),
            server("0", "http://h/"),
        ],
        &no_existing(),
    );
    assert_eq!(names(&accepted), ["ccpanes-mac", "a_1", "0"]);
}

#[test]
fn rejects_bad_names() {
    let long = "a".repeat(41);
    let ok_max = "a".repeat(40);
    let accepted = validate_extra_mcp_servers(
        &[
            server("", "http://h/"),
            server("Upper", "http://h/"),
            server("-lead", "http://h/"),
            server("_lead", "http://h/"),
            server("has space", "http://h/"),
            server("dot.name", "http://h/"),
            server(&long, "http://h/"),
            server(&ok_max, "http://h/"),
        ],
        &no_existing(),
    );
    assert_eq!(names(&accepted), [ok_max.as_str()]);
}

#[test]
fn rejects_reserved_and_colliding_names() {
    let existing = HashSet::from(["shared-one".to_string(), "workspace-x".to_string()]);
    let accepted = validate_extra_mcp_servers(
        &[
            server("ccpanes", "http://h/"),
            server("shared-one", "http://h/"),
            server("workspace-x", "http://h/"),
            server("fresh", "http://h/"),
            server("fresh", "http://other/"),
        ],
        &existing,
    );
    assert_eq!(names(&accepted), ["fresh"]);
    assert_eq!(accepted[0].url, "http://h/");
}

#[test]
fn existing_names_cover_ccpanes_hub_shared_and_workspace() {
    let shared = HashMap::from([("lib".to_string(), "http://127.0.0.1:1/mcp".to_string())]);
    let workspace = BTreeMap::from([("ws".to_string(), serde_json::json!({"command": "x"}))]);
    let existing = already_injected_mcp_names(&shared, &workspace);
    for name in ["ccpanes", "ccpanes-hub", "lib", "ws"] {
        assert!(existing.contains(name), "{name}");
    }
}

#[test]
fn rejects_non_http_urls() {
    let accepted = validate_extra_mcp_servers(
        &[
            server("a", "ftp://h/mcp"),
            server("b", "file:///etc/passwd"),
            server("c", "not a url"),
            server("d", "ws://h/mcp"),
            server("e", "HTTPS://Example.com/mcp"),
        ],
        &no_existing(),
    );
    assert_eq!(names(&accepted), ["e"]);
}

#[test]
fn rejects_invalid_headers() {
    let accepted = validate_extra_mcp_servers(
        &[
            with_header(server("a", "http://h/"), "Bad Header", "v"),
            with_header(server("b", "http://h/"), "", "v"),
            with_header(server("c", "http://h/"), "X-Ok", "line\r\nInjected: 1"),
            with_header(server("d", "http://h/"), "X-Ok", "fine"),
        ],
        &no_existing(),
    );
    assert_eq!(names(&accepted), ["d"]);
}

#[test]
fn caps_entry_count_at_four() {
    let requested: Vec<_> = (0..6)
        .map(|i| server(&format!("s{i}"), "http://h/"))
        .collect();
    let accepted = validate_extra_mcp_servers(&requested, &no_existing());
    assert_eq!(names(&accepted), ["s0", "s1", "s2", "s3"]);
}

#[test]
fn invalid_entries_do_not_count_toward_the_cap() {
    let mut requested = vec![server("Bad", "http://h/"), server("bad2", "ftp://h/")];
    requested.extend((0..4).map(|i| server(&format!("s{i}"), "http://h/")));
    let accepted = validate_extra_mcp_servers(&requested, &no_existing());
    assert_eq!(accepted.len(), MAX_EXTRA_MCP_SERVERS);
}

#[test]
fn caps_total_header_value_bytes() {
    let big = "x".repeat(3000);
    let accepted = validate_extra_mcp_servers(
        &[
            with_header(server("a", "http://h/"), "X-A", &big),
            with_header(server("b", "http://h/"), "X-B", &big),
            with_header(server("c", "http://h/"), "X-C", "small"),
        ],
        &no_existing(),
    );
    assert_eq!(names(&accepted), ["a", "c"]);

    let exact = "y".repeat(MAX_EXTRA_MCP_HEADER_BYTES);
    let accepted = validate_extra_mcp_servers(
        &[with_header(server("a", "http://h/"), "X-A", &exact)],
        &no_existing(),
    );
    assert_eq!(accepted.len(), 1);
    let over = "y".repeat(MAX_EXTRA_MCP_HEADER_BYTES + 1);
    let accepted = validate_extra_mcp_servers(
        &[with_header(server("a", "http://h/"), "X-A", &over)],
        &no_existing(),
    );
    assert!(accepted.is_empty());
}

fn resolve_for(
    cli: &str,
    runtime: &str,
    skip_mcp: bool,
    requested: &[ExtraMcpServer],
) -> ExtraMcpInjection {
    let registry = CliToolRegistry::with_builtin_adapters();
    let profile = registry.injection_profile(cli);
    ExtraMcpInjection::resolve(
        requested,
        ExtraMcpScope {
            skip_mcp,
            cli_tool: cli,
            runtime_kind: runtime,
            injection_profile: &profile,
            existing_names: already_injected_mcp_names(&HashMap::new(), &BTreeMap::new()),
        },
    )
}

fn mac_server() -> ExtraMcpServer {
    with_header(
        server("ccpanes-mac", "http://192.168.1.2:4000/mcp"),
        "Authorization",
        "Bearer mac-token",
    )
}

#[test]
fn skip_mcp_drops_all_extra_servers() {
    let injection = resolve_for("claude", "local", true, &[mac_server()]);
    assert!(injection.is_empty());
}

#[test]
fn ssh_runtime_drops_extra_servers() {
    let injection = resolve_for("claude", "ssh", false, &[mac_server()]);
    assert!(injection.is_empty());
}

#[test]
fn wsl_runtime_keeps_headers_for_claude_only() {
    let resolve = |cli: &str| {
        resolve_for(
            cli,
            "wsl",
            false,
            &[mac_server(), server("plain", "http://192.168.1.2:4000/mcp")],
        )
    };
    let claude = resolve("claude");
    assert_eq!(
        claude.urls.keys().collect::<Vec<_>>(),
        ["ccpanes-mac", "plain"]
    );
    assert_eq!(
        claude.remote["ccpanes-mac"].headers["Authorization"],
        "Bearer mac-token"
    );
    for cli in ["codex", "opencode"] {
        assert_eq!(
            resolve(cli).urls.keys().collect::<Vec<_>>(),
            ["plain"],
            "{cli}"
        );
    }
}

#[test]
fn cli_without_remote_mcp_skips_extra_servers() {
    for cli in ["none", "kiro", "fx", "muse", "freehand"] {
        assert!(
            resolve_for(cli, "local", false, &[mac_server()]).is_empty(),
            "{cli}"
        );
    }
    for cli in ["claude", "codex", "opencode", "gemini", "pi"] {
        let injection = resolve_for(cli, "local", false, &[mac_server()]);
        assert_eq!(
            injection.remote["ccpanes-mac"].headers["Authorization"], "Bearer mac-token",
            "{cli}"
        );
    }
}

#[test]
fn merge_into_keeps_existing_entries_and_extends_allowlist() {
    let injection = resolve_for(
        "codex",
        "local",
        false,
        &[mac_server(), server("other", "http://h/mcp")],
    );
    let mut urls = HashMap::from([("other".to_string(), "http://existing/".to_string())]);
    let mut remote = BTreeMap::new();
    let mut allowed = vec!["lib".to_string()];
    injection.merge_into(&mut urls, &mut remote, Some(&mut allowed));
    assert_eq!(urls["other"], "http://existing/");
    assert_eq!(urls["ccpanes-mac"], "http://192.168.1.2:4000/mcp");
    assert_eq!(remote["ccpanes-mac"].transport, "http");
    assert!(!remote.contains_key("other"));
    assert_eq!(allowed, ["lib", "ccpanes-mac"]);
}

/// 端到端到 adapter：Claude 本机启动拿到附加 server（带请求头），ccpanes 仍在。
#[test]
fn claude_launch_mcp_config_contains_extra_server_and_ccpanes() {
    let temp = tempfile::tempdir().unwrap();
    // 账号目录指到临时目录：Claude adapter 读 / 清理的 `.claude.json` 落在这里，不碰真实 HOME。
    let account_dir = temp.path().join("account");
    std::fs::create_dir_all(&account_dir).unwrap();
    let data_dir = temp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();

    let injection = resolve_for("claude", "local", false, &[mac_server()]);
    let mut shared_mcp_urls = HashMap::new();
    let mut shared_mcp_remote = BTreeMap::new();
    injection.merge_into(&mut shared_mcp_urls, &mut shared_mcp_remote, None);

    let session_id = "extra-mcp-test-session".to_string();
    let ctx = CliAdapterContext {
        session_id: session_id.clone(),
        project_path: temp.path().to_string_lossy().into_owned(),
        workspace_path: None,
        provider: Some(CliProvider {
            config_dir: Some(account_dir.to_string_lossy().into_owned()),
            ..Default::default()
        }),
        executable_override: Some("/bin/echo".to_string()),
        adapter_options: HashMap::new(),
        resume_id: None,
        issued_session_id: None,
        skip_mcp: false,
        skip_ccpanes_mcp: false,
        yolo_mode: false,
        append_system_prompt: None,
        initial_prompt: None,
        orchestrator_port: Some(45678),
        orchestrator_token: Some("orch-token".to_string()),
        launch_id: None,
        data_dir: data_dir.clone(),
        shared_mcp_urls,
        shared_mcp_stdio: BTreeMap::new(),
        shared_mcp_remote,
        hub_covered_mcp_servers: Vec::new(),
        allowed_mcp_server_ids: Vec::new(),
        disable_unlisted_mcp_servers: false,
        skill_mount_paths: Vec::new(),
        workspace_mcp_servers: BTreeMap::new(),
    };
    let registry = CliToolRegistry::with_builtin_adapters();
    let result = registry.get("claude").unwrap().build_command(&ctx).unwrap();
    let flag = result
        .args
        .iter()
        .position(|arg| arg == "--mcp-config")
        .expect("--mcp-config present");
    let config: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&result.args[flag + 1]).unwrap()).unwrap();
    let servers = &config["mcpServers"];
    assert_eq!(servers["ccpanes-mac"]["type"], "http");
    assert_eq!(servers["ccpanes-mac"]["url"], "http://192.168.1.2:4000/mcp");
    assert_eq!(
        servers["ccpanes-mac"]["headers"]["Authorization"],
        "Bearer mac-token"
    );
    assert!(servers.get("ccpanes").is_some(), "ccpanes must stay");
}
