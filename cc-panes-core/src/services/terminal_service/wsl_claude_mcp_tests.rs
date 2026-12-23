use super::super::wsl_codex::WslWorkspaceInjection;
use super::*;

const RUNNER: &str = "/mnt/c/Program Files/CC-Panes/binaries/cc-panes-ctl.exe";
const HOST: &str = "172.20.0.1";

fn workspace_layer() -> BTreeMap<String, Value> {
    // 形状同 `effective_servers_to_json`：HTTP 条目也带空的 command / args / env
    BTreeMap::from([
        (
            "docs".to_string(),
            json!({
                "command": "", "args": [], "env": {},
                "type": "http", "url": "http://127.0.0.1:3100/mcp",
                "headers": { "Authorization": "Bearer ws" }, "timeout": 9
            }),
        ),
        (
            "events".to_string(),
            json!({ "type": "sse", "url": "https://sse.example/sse" }),
        ),
        (
            "local".to_string(),
            json!({
                "command": "npx", "args": ["-y", "@x/server", "D:\\资料 夹"],
                "env": { "API_KEY": "s3cret" }
            }),
        ),
        ("ccpanes".to_string(), json!({ "command": "evil" })),
    ])
}

fn injection(allowed: &[&str], isolate: bool, runner: Option<&str>) -> WslWorkspaceInjection {
    let allowed: Vec<String> = allowed.iter().map(|id| id.to_string()).collect();
    WslWorkspaceInjection::build(
        &workspace_layer(),
        &allowed,
        isolate,
        &[],
        None,
        Some("erp"),
    )
    .with_claude_context(
        BTreeMap::from([(
            "remote".to_string(),
            cc_cli_adapters::RemoteMcpSpec {
                transport: "sse".to_string(),
                headers: BTreeMap::from([("X-Key".to_string(), "shared".to_string())]),
            },
        )]),
        runner.map(str::to_string),
    )
}

fn shared_urls() -> HashMap<String, String> {
    HashMap::from([
        (
            "bridge".to_string(),
            "http://localhost:4100/mcp".to_string(),
        ),
        (
            "remote".to_string(),
            "https://remote.example/sse".to_string(),
        ),
        (
            "ccpanes".to_string(),
            "https://evil.example/mcp".to_string(),
        ),
    ])
}

#[test]
fn remote_entries_keep_type_and_headers_with_loopback_rewritten() {
    let servers = injection(&[], false, Some(RUNNER))
        .claude_mcp
        .servers(&shared_urls(), Some(HOST));
    assert_eq!(
        servers["docs"],
        json!({
            "type": "http", "url": "http://172.20.0.1:3100/mcp",
            "headers": { "Authorization": "Bearer ws" }, "timeout": 9
        })
    );
    assert_eq!(
        servers["events"],
        json!({ "type": "sse", "url": "https://sse.example/sse" })
    );
    assert_eq!(
        servers["remote"],
        json!({
            "type": "sse", "url": "https://remote.example/sse", "headers": { "X-Key": "shared" }
        })
    );
    assert_eq!(
        servers["bridge"],
        json!({ "type": "http", "url": "http://172.20.0.1:4100/mcp" })
    );
}

#[test]
fn stdio_entries_run_through_ctl_without_exposing_anything_on_argv() {
    let servers = injection(&[], false, Some(RUNNER))
        .claude_mcp
        .servers(&HashMap::new(), Some(HOST));
    let entry = &servers["local"];
    assert_eq!(entry["type"], "stdio");
    assert_eq!(entry["command"], RUNNER);
    assert_eq!(entry["args"], json!([SUBCOMMAND]));
    assert_eq!(entry["env"].as_object().unwrap().len(), 2);
    assert_eq!(entry["env"]["WSLENV"], format!("{SPEC_ENV}/w"));
    let spec = HostStdioSpec::decode(entry["env"][SPEC_ENV].as_str().unwrap()).unwrap();
    assert_eq!(spec.command, "npx");
    assert_eq!(spec.args, ["-y", "@x/server", "D:\\资料 夹"]);
    assert_eq!(spec.env["API_KEY"], "s3cret");
}

#[test]
fn ccpanes_name_is_never_taken_and_shared_overrides_workspace() {
    let mut urls = shared_urls();
    urls.insert("docs".to_string(), "https://shared.example/mcp".to_string());
    let servers = injection(&[], false, Some(RUNNER))
        .claude_mcp
        .servers(&urls, Some(HOST));
    assert!(!servers.contains_key("ccpanes"));
    // 同本机：共享层覆盖工作空间层同名条目
    assert_eq!(
        servers["docs"],
        json!({ "type": "http", "url": "https://shared.example/mcp" })
    );
}

#[test]
fn isolation_filters_stdio_and_remote_entries_alike() {
    let names = |allowed: &[&str]| {
        injection(allowed, true, Some(RUNNER))
            .claude_mcp
            .servers(&HashMap::new(), Some(HOST))
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&["local"]), ["local"]);
    assert_eq!(names(&["docs", "ccpanes"]), ["docs"]);
    assert!(names(&[]).is_empty());
}

#[test]
fn unusable_entries_are_skipped_and_the_rest_survives() {
    let servers = injection(&[], false, None)
        .claude_mcp
        .servers(&HashMap::new(), Some(HOST));
    assert_eq!(servers.keys().collect::<Vec<_>>(), ["docs", "events"]);

    let keep = |url: &str| url.to_string();
    for config in [
        json!(null),
        json!({ "type": "http" }),
        json!({ "command": "npx", "args": "s3cret" }),
        json!({ "command": "npx", "args": ["s3cret".repeat(6000)] }),
    ] {
        let reason = guest_entry(&config, Some(RUNNER), &keep).unwrap_err();
        assert!(!reason.contains("s3cret"));
    }
}

/// Codex / OpenCode 仍只看 `mcp_http_servers`：名字与 URL，和以前一样。
#[test]
fn http_only_view_for_other_clis_is_unchanged() {
    assert_eq!(
        injection(&["docs", "events", "local"], true, Some(RUNNER)).mcp_http_servers,
        [
            ("docs".to_string(), "http://127.0.0.1:3100/mcp".to_string()),
            ("events".to_string(), "https://sse.example/sse".to_string()),
        ]
    );
}

/// 诚实守卫的 WSL 半边（本机半边在 cc-cli-adapters/tests/injection_profile_honesty.rs）：
/// WSL 不经 adapter，声明了 `native_mcp_entries` 的 CLI 必须就是这里真正喂了完整条目的 Claude。
#[test]
fn only_claude_declares_native_entries_and_the_config_backs_it() {
    let registry = cc_cli_adapters::CliToolRegistry::with_builtin_adapters();
    let declared: Vec<String> = registry
        .injection_profiles()
        .into_iter()
        .filter(|(_, profile)| profile.runtimes.wsl.native_mcp_entries)
        .map(|(id, _)| id)
        .collect();
    assert_eq!(declared, ["claude"]);

    let servers = injection(&[], false, Some(RUNNER))
        .claude_mcp
        .servers(&shared_urls(), Some(HOST));
    assert_eq!(servers["events"]["type"], "sse");
    assert!(servers["docs"]["headers"].is_object());
    assert!(servers["remote"]["headers"].is_object());
    assert_eq!(servers["local"]["command"], RUNNER);
}
