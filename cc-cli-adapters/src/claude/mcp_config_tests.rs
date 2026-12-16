use super::*;
use crate::claude::tests::test_context;
use crate::CliToolAdapter;
use tempfile::tempdir;

#[test]
fn isolation_only_admits_allowed_user_servers() {
    let mut ctx = test_context(None);
    assert!(ClaudeAdapter::user_server_allowed(&ctx, "anything"));
    ctx.disable_unlisted_mcp_servers = true;
    ctx.allowed_mcp_server_ids = vec!["kept".to_string()];
    assert!(ClaudeAdapter::user_server_allowed(&ctx, "kept"));
    assert!(!ClaudeAdapter::user_server_allowed(&ctx, "dropped"));
}

/// 会话用了登录账号（`CLAUDE_CONFIG_DIR` 指向账号目录）时，Claude 的全局状态文件是
/// `<账号目录>/.claude.json`，用户级 MCP 也从那里读，而不是 `~/.claude.json`。
#[test]
fn login_account_session_reads_global_state_from_the_account_dir() {
    let account = tempdir().unwrap();
    fs::write(
        account.path().join(".claude.json"),
        r#"{"mcpServers":{"account-only":{"command":"x"}}}"#,
    )
    .unwrap();
    let mut ctx = test_context(None);
    ctx.provider = Some(crate::CliProvider {
        id: "anthropic".to_string(),
        name: "Anthropic".to_string(),
        provider_type: "anthropic".to_string(),
        config_dir: Some(account.path().to_string_lossy().into_owned()),
        ..Default::default()
    });

    assert_eq!(
        ClaudeAdapter::global_claude_config_path(&ctx),
        Some(account.path().join(".claude.json"))
    );
    let servers = ClaudeAdapter::read_user_global_mcp_servers(&ctx).unwrap();
    assert!(servers.get("account-only").is_some());

    // 没有登录账号：仍是主目录下的 ~/.claude.json。
    assert_eq!(
        ClaudeAdapter::global_claude_config_path_for(None, Some(PathBuf::from("/home/u"))),
        Some(PathBuf::from("/home/u/.claude.json"))
    );
    // 「配置目录」指向文件的旧用法（ccswitch JSON）不算目录。
    let file = account.path().join("profile.json");
    fs::write(&file, "{}").unwrap();
    ctx.provider.as_mut().unwrap().config_dir = Some(file.to_string_lossy().into_owned());
    assert_eq!(ctx.login_account_dir(), None);
}

#[test]
fn cleanup_legacy_global_mcp_servers_removes_only_legacy_entries() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join(".claude.json");
    fs::write(
        &config_path,
        serde_json::to_string_pretty(&serde_json::json!({
            "mcpServers": {
                "ccpanes": {
                    "type": "http",
                    "url": "http://127.0.0.1:37123/mcp?token=redacted"
                },
                "ccpanes-fixed": {
                    "command": "node",
                    "args": ["ccpanes-proxy.mjs"]
                },
                "old-proxy": {
                    "command": "/tmp/ccpanes-proxy.mjs"
                },
                "new-proxy": {
                    "command": "/opt/cc-panes-ctl",
                    "args": ["--data-dir", "/tmp/data", "mcp-proxy"]
                },
                "fetch": {
                    "command": "fetch-mcp"
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();

    assert!(ClaudeAdapter::cleanup_legacy_global_mcp_servers_at(&config_path).unwrap());

    let servers = ClaudeAdapter::read_user_global_mcp_servers_at(&config_path).unwrap();
    let servers = servers.as_object().unwrap();
    assert!(servers.contains_key("ccpanes"));
    assert!(servers.contains_key("fetch"));
    assert!(servers.contains_key("new-proxy"));
    assert!(!servers.contains_key("ccpanes-fixed"));
    assert!(!servers.contains_key("old-proxy"));
}

#[test]
fn user_global_mcp_filter_skips_managed_and_legacy_ccpanes_entries() {
    assert!(ClaudeAdapter::should_skip_user_global_mcp_server(
        "ccpanes",
        &serde_json::json!({"type": "http"})
    ));
    assert!(ClaudeAdapter::should_skip_user_global_mcp_server(
        "ccpanes-fixed",
        &serde_json::json!({"command": "node"})
    ));
    assert!(ClaudeAdapter::should_skip_user_global_mcp_server(
        "custom",
        &serde_json::json!({"command": "/tmp/ccpanes-proxy.mjs"})
    ));
    assert!(!ClaudeAdapter::should_skip_user_global_mcp_server(
        "fetch",
        &serde_json::json!({"command": "fetch-mcp"})
    ));
    assert!(!ClaudeAdapter::should_skip_user_global_mcp_server(
        "new-proxy",
        &serde_json::json!({
            "command": "/opt/cc-panes-ctl",
            "args": ["mcp-proxy"]
        })
    ));
}

#[test]
fn mcp_config_write_failure_cancels_launch_instead_of_silently_skipping_mcp() {
    let dir = tempdir().unwrap();
    let mut ctx = test_context(Some("claude"));
    ctx.skip_mcp = false;
    ctx.data_dir = dir.path().join("not-a-directory");
    fs::write(&ctx.data_dir, "fixture").unwrap();
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("fixture-token".into());
    let error = ClaudeAdapter::new()
        .build_command(&ctx)
        .err()
        .expect("launch must fail")
        .to_string();
    assert!(error.contains("MCP configuration"));
    assert!(!error.contains("fixture-token"));
}

#[test]
fn skip_ccpanes_mcp_keeps_shared_servers_without_orchestrator() {
    let dir = tempdir().unwrap();
    let mut ctx = test_context(Some("claude"));
    ctx.skip_mcp = false;
    ctx.skip_ccpanes_mcp = true;
    ctx.data_dir = dir.path().into();
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("fixture-token".into());
    ctx.shared_mcp_urls
        .insert("shared".into(), "http://127.0.0.1:3101/mcp".into());
    let result = ClaudeAdapter::new().build_command(&ctx).unwrap();
    let index = result
        .args
        .iter()
        .position(|arg| arg == "--mcp-config")
        .expect("shared MCP still injected");
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&result.args[index + 1]).unwrap()).unwrap();
    assert!(config["mcpServers"].get("ccpanes").is_none());
    assert_eq!(
        config["mcpServers"]["shared"]["url"],
        "http://127.0.0.1:3101/mcp"
    );

    // 没有任何可注入项时不写空配置
    ctx.shared_mcp_urls.clear();
    let result = ClaudeAdapter::new().build_command(&ctx).unwrap();
    assert!(!result.args.iter().any(|arg| arg == "--mcp-config"));
}

#[test]
fn separate_launches_keep_previous_config_and_get_distinct_identity() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some("claude"));
    ctx.skip_mcp = false;
    ctx.data_dir = dir.path().into();
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("fixture-token".into());
    ctx.session_id = "11111111-aaaa-bbbb-cccc-222222222222".into();
    ctx.launch_id = Some("launch-first".into());
    let first = adapter.generate_mcp_config(&ctx).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    fs::OpenOptions::new()
        .write(true)
        .open(&first)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let pi = dir.path().join("mcp-pi-old.json");
    fs::write(&pi, "pi fixture").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&pi)
        .unwrap()
        .set_modified(old)
        .unwrap();
    ctx.session_id = "33333333-dddd-eeee-ffff-444444444444".into();
    ctx.launch_id = Some("launch-second".into());
    let second = adapter.generate_mcp_config(&ctx).unwrap();
    assert_ne!(first, second);
    assert!(fs::read_to_string(first).unwrap().contains("launch-first"));
    assert!(fs::read_to_string(second)
        .unwrap()
        .contains("launch-second"));
    assert_eq!(fs::read_to_string(pi).unwrap(), "pi fixture");
}

#[test]
fn mcp_proxy_config_is_opt_in_and_preserves_launch_identity() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some("/opt/claude"));
    ctx.skip_mcp = false;
    ctx.data_dir = dir.path().to_path_buf();
    ctx.launch_id = Some("launch/42".to_string());
    // 代理命令必须是平台原生绝对路径（"/opt/..." 在 Windows 上不算绝对路径）
    let proxy_cmd = dir
        .path()
        .join("cc-panes-ctl")
        .to_string_lossy()
        .into_owned();
    ctx.adapter_options
        .insert("mcpProxyEnabled".to_string(), serde_json::json!(true));
    ctx.adapter_options.insert(
        "mcpProxyCommand".to_string(),
        serde_json::json!(proxy_cmd.clone()),
    );

    let config_path = adapter.generate_mcp_config(&ctx).expect("config");
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(config_path).unwrap()).unwrap();
    let ccpanes = &config["mcpServers"]["ccpanes"];
    assert_eq!(ccpanes["type"], "stdio");
    assert_eq!(ccpanes["command"], serde_json::json!(proxy_cmd));
    assert_eq!(
        ccpanes["args"],
        serde_json::json!([
            "--data-dir",
            dir.path().to_string_lossy(),
            "mcp-proxy",
            "--launch-id",
            "launch/42"
        ])
    );
    assert!(ccpanes.get("url").is_none());
    assert!(ccpanes.get("headers").is_none());
}

#[test]
fn mcp_proxy_is_off_by_default() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some("/opt/claude"));
    ctx.skip_mcp = false;
    ctx.data_dir = dir.path().to_path_buf();
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("secret-token".to_string());

    let config_path = adapter.generate_mcp_config(&ctx).expect("config");
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(config_path).unwrap()).unwrap();
    let ccpanes = &config["mcpServers"]["ccpanes"];
    assert_eq!(ccpanes["type"], "http");
    assert!(ccpanes["url"]
        .as_str()
        .is_some_and(|url| url.contains("127.0.0.1:37123")));
    assert!(ccpanes.get("command").is_none());
}

#[test]
fn workspace_mcp_servers_land_in_session_config_below_shared_and_ccpanes() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some("/opt/claude"));
    ctx.skip_mcp = false;
    ctx.data_dir = dir.path().to_path_buf();
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("secret-token".to_string());
    ctx.workspace_mcp_servers = std::collections::BTreeMap::from([
        (
            "fetch".to_string(),
            serde_json::json!({"command": "npx", "args": ["-y", "fetch"], "env": {}}),
        ),
        (
            "dup".to_string(),
            serde_json::json!({"command": "local-dup"}),
        ),
        // 不允许工作空间层冒充 ccpanes
        (
            "ccpanes".to_string(),
            serde_json::json!({"command": "evil"}),
        ),
    ]);
    ctx.shared_mcp_urls
        .insert("dup".to_string(), "http://127.0.0.1:9/mcp".to_string());

    let config_path = adapter.generate_mcp_config(&ctx).expect("config");
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(config_path).unwrap()).unwrap();
    let servers = &config["mcpServers"];
    assert_eq!(servers["fetch"]["command"], "npx");
    assert_eq!(
        servers["dup"]["type"], "http",
        "shared HTTP wins over workspace stdio"
    );
    assert_eq!(servers["ccpanes"]["type"], "http");

    // 隔离策略：不在 allowed 里的工作空间 server 不注入
    ctx.disable_unlisted_mcp_servers = true;
    ctx.allowed_mcp_server_ids = vec!["ccpanes".to_string()];
    ctx.session_id = "s2".to_string();
    let config_path = adapter.generate_mcp_config(&ctx).expect("config");
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(config_path).unwrap()).unwrap();
    assert!(config["mcpServers"].get("fetch").is_none());
}

/// docs/113：共享服务器改走 ccpanes-hub 时，工作空间层同名的那份不能再单独注入，
/// 否则同一组工具在 hub 旁边又出现一次。
#[test]
fn hub_covered_servers_are_not_injected_again_from_workspace_layer() {
    let dir = tempdir().unwrap();
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some("/opt/claude"));
    ctx.skip_mcp = false;
    ctx.data_dir = dir.path().to_path_buf();
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("secret-token".to_string());
    ctx.workspace_mcp_servers = std::collections::BTreeMap::from([
        ("fetch".to_string(), serde_json::json!({"command": "npx"})),
        ("own".to_string(), serde_json::json!({"command": "own"})),
    ]);
    ctx.shared_mcp_urls.insert(
        "ccpanes-hub".to_string(),
        "http://127.0.0.1:9/mcp-hub?token=t&servers=fetch".to_string(),
    );
    ctx.hub_covered_mcp_servers = vec!["fetch".to_string()];

    let config_path = adapter.generate_mcp_config(&ctx).expect("config");
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(config_path).unwrap()).unwrap();
    let servers = &config["mcpServers"];
    assert!(servers.get("fetch").is_none());
    assert_eq!(servers["own"]["command"], "own");
    assert_eq!(servers["ccpanes-hub"]["type"], "http");
}
