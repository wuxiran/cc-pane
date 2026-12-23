use super::*;
use crate::codex::tests::{login_account_context, test_context};
use crate::CliToolAdapter;
use tempfile::tempdir;

#[test]
fn skip_ccpanes_mcp_disables_ccpanes_but_keeps_shared_overrides() {
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    ctx.skip_mcp = false;
    ctx.skip_ccpanes_mcp = true;
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("fixture-token".into());
    ctx.shared_mcp_urls
        .insert("shared".into(), "http://127.0.0.1:3101/mcp".into());
    let args = CodexAdapter::new().build_command(&ctx).unwrap().args;
    assert!(args
        .iter()
        .any(|arg| arg == "mcp_servers.ccpanes.enabled=false"));
    assert!(!args.iter().any(|arg| arg.contains("fixture-token")));
    assert!(args
        .iter()
        .any(|arg| arg.starts_with("mcp_servers.shared.url=")));
}

/// MCP 隔离枚举的是账号目录里的 config.toml（Codex 这次实际加载的那份）。
#[test]
fn login_account_session_enumerates_mcp_servers_from_the_account_config() {
    let account = tempdir().unwrap();
    fs::write(
        account.path().join("config.toml"),
        "[mcp_servers.account-only]\ncommand = \"x\"\n",
    )
    .unwrap();
    let mut ctx = login_account_context(account.path());
    ctx.skip_mcp = false;
    ctx.disable_unlisted_mcp_servers = true;

    let result = CodexAdapter::new().build_command(&ctx).unwrap();

    assert!(
        result
            .args
            .iter()
            .any(|arg| arg == "mcp_servers.account-only.enabled=false"),
        "unlisted server from the account config must be disabled: {:?}",
        result.args
    );
}

#[test]
fn mcp_overrides_use_codex_toml_dotted_keys() {
    let mut args = Vec::new();

    CodexAdapter::push_mcp_url_override(&mut args, "context 7", "http://127.0.0.1:3100/mcp");
    CodexAdapter::push_mcp_enabled_override(&mut args, "ccpanes", false);

    assert_eq!(
        args,
        vec![
            "-c",
            "mcp_servers.\"context 7\".url=\"http://127.0.0.1:3100/mcp\"",
            "-c",
            "mcp_servers.ccpanes.enabled=false",
        ]
    );
}

#[test]
fn workspace_mcp_servers_expand_to_dotted_overrides_and_respect_policy() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex"));
    ctx.skip_mcp = false;
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("t".to_string());
    ctx.workspace_mcp_servers = std::collections::BTreeMap::from([
        (
            "fetch".to_string(),
            serde_json::json!({"command": "npx", "args": ["-y", "fetch"], "env": {"API_KEY": "k"}}),
        ),
        (
            "remote".to_string(),
            serde_json::json!({"type": "http", "url": "https://x/mcp"}),
        ),
        ("broken".to_string(), serde_json::json!({"env": {}})),
        // 同名 shared 优先，工作空间条目不展开
        ("dup".to_string(), serde_json::json!({"command": "local"})),
    ]);
    ctx.shared_mcp_urls
        .insert("dup".to_string(), "http://127.0.0.1:1/mcp".to_string());

    let mut args = Vec::new();
    adapter.push_mcp_overrides(&mut args, &ctx);
    let joined = args.join("\n");
    assert!(joined.contains("mcp_servers.fetch.command=\"npx\""));
    assert!(joined.contains("mcp_servers.fetch.args=[\"-y\", \"fetch\"]"));
    assert!(joined.contains("mcp_servers.fetch.env={API_KEY = \"k\"}"));
    assert!(joined.contains("mcp_servers.fetch.enabled=true"));
    assert!(joined.contains("mcp_servers.remote.url=\"https://x/mcp\""));
    assert!(!joined.contains("mcp_servers.broken"));
    assert!(!joined.contains("mcp_servers.dup.command"));
    assert!(joined.contains("mcp_servers.dup.url=\"http://127.0.0.1:1/mcp\""));

    // 隔离模式：只放行 allowed 里的名字
    ctx.disable_unlisted_mcp_servers = true;
    ctx.allowed_mcp_server_ids = vec!["remote".to_string()];
    let mut args = Vec::new();
    adapter.push_mcp_overrides(&mut args, &ctx);
    let joined = args.join("\n");
    assert!(!joined.contains("mcp_servers.fetch."));
    assert!(joined.contains("mcp_servers.remote.url="));
}

#[test]
fn ccpanes_mcp_overrides_omit_bearer_env_var() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex"));
    ctx.skip_mcp = false;
    ctx.resume_id = None;
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("secret-token".to_string());
    ctx.launch_id = Some("launch-1".to_string());

    let mut args = Vec::new();
    adapter.push_mcp_overrides(&mut args, &ctx);

    assert!(args.iter().any(|arg| arg
        == "mcp_servers.ccpanes.url=\"http://127.0.0.1:37123/mcp?token=secret-token&launchId=launch-1\""));
    assert!(args
        .iter()
        .any(|arg| arg == "mcp_servers.ccpanes.enabled=true"));
    assert!(args
        .iter()
        .any(|arg| arg.starts_with("mcp_servers.ccpanes.enabled_tools=[")));
    assert!(args
        .iter()
        .any(|arg| arg.contains("\"dispatch_task\"") && arg.contains("enabled_tools=")));
    assert!(!args.iter().any(|arg| arg.contains("\"create_workspace\"")));
    assert!(!args.iter().any(|arg| arg.contains("bearer_token_env_var")));
}

#[test]
fn yolo_launch_auto_approves_ccpanes_mcp_tools_only_when_ccpanes_is_configured() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex"));
    ctx.skip_mcp = false;
    ctx.resume_id = None;
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("secret-token".to_string());
    let approve = "mcp_servers.ccpanes.default_tools_approval_mode=\"approve\"";

    let mut default_args = Vec::new();
    adapter.push_mcp_overrides(&mut default_args, &ctx);
    assert!(!default_args.iter().any(|arg| arg == approve));

    ctx.yolo_mode = true;
    let mut yolo_args = Vec::new();
    adapter.push_mcp_overrides(&mut yolo_args, &ctx);
    let index = yolo_args.iter().position(|arg| arg == approve).unwrap();
    assert_eq!(yolo_args[index - 1], "-c");

    // Without a ccpanes transport, a lone approval key would be an invalid server entry.
    ctx.orchestrator_port = None;
    let mut no_server = Vec::new();
    adapter.push_mcp_overrides(&mut no_server, &ctx);
    assert!(!no_server
        .iter()
        .any(|arg| arg.contains("mcp_servers.ccpanes.")));
}

#[test]
fn ccpanes_mcp_proxy_override_is_opt_in_and_precedes_resume() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex"));
    ctx.skip_mcp = false;
    ctx.launch_id = Some("launch/42".to_string());
    let dir = tempdir().unwrap();
    ctx.data_dir = dir.path().to_path_buf();
    // 代理命令必须是平台原生绝对路径（"/opt/..." 在 Windows 上不算绝对路径）
    let proxy_cmd = dir
        .path()
        .join("cc-panes-ctl")
        .to_string_lossy()
        .into_owned();
    ctx.adapter_options
        .insert("mcpProxyEnabled".to_string(), serde_json::json!(true));
    ctx.adapter_options
        .insert("mcpProxyCommand".to_string(), serde_json::json!(proxy_cmd));

    let result = adapter.build_command(&ctx).expect("build command");
    let command_pos = result
        .args
        .iter()
        .position(|arg| arg.contains("mcp_servers.ccpanes.command="))
        .expect("stdio command override");
    let args_override = result
        .args
        .iter()
        .find(|arg| arg.contains("mcp_servers.ccpanes.args="))
        .expect("stdio args override");
    let resume_pos = result
        .args
        .iter()
        .position(|arg| arg == "resume")
        .expect("resume");

    assert!(command_pos < resume_pos, "-c must precede resume");
    assert!(args_override.contains("mcp-proxy"));
    assert!(args_override.contains("launch/42"));
    assert!(!result
        .args
        .iter()
        .any(|arg| arg.contains("mcp_servers.ccpanes.url=")));
    assert!(!result.args.iter().any(|arg| arg.contains("secret-token")));
}

#[test]
fn mcp_isolation_disables_configured_servers_outside_allowlist() {
    let mut args = Vec::new();
    let configured = BTreeSet::from([
        "ccpanes".to_string(),
        "fetch".to_string(),
        "chrome-devtools-windows".to_string(),
        "Desktop Commander".to_string(),
    ]);

    CodexAdapter::push_mcp_isolation_overrides_for_names(
        &mut args,
        &["ccpanes".to_string(), "fetch".to_string()],
        configured,
    );

    assert_eq!(
        args,
        vec![
            "-c",
            "mcp_servers.\"Desktop Commander\".enabled=false",
            "-c",
            "mcp_servers.chrome-devtools-windows.enabled=false",
        ]
    );
}

#[test]
fn hub_covered_names_only_disable_sections_the_user_config_has() {
    let configured = BTreeSet::from(["fetch".to_string(), "mine".to_string()]);
    let covered = vec!["fetch".to_string(), "chrome".to_string()];
    assert_eq!(
        CodexAdapter::hub_covered_names_to_disable(&covered, &configured),
        vec!["fetch".to_string()]
    );
    assert!(CodexAdapter::hub_covered_names_to_disable(&[], &configured).is_empty());
}

fn approve(name: &str) -> String {
    format!("mcp_servers.{name}.default_tools_approval_mode=\"approve\"")
}

/// issue #64 第 4 条：YOLO worker 也会停在别家 MCP server 的工具确认框上。
#[test]
fn yolo_launch_auto_approves_every_mcp_server_the_session_loads() {
    let account = tempdir().unwrap();
    fs::write(
        account.path().join("config.toml"),
        "[mcp_servers.user-tool]\ncommand = \"x\"\n[mcp_servers.hubbed]\ncommand = \"y\"\n",
    )
    .unwrap();
    let mut ctx = login_account_context(account.path());
    ctx.executable_override = Some("codex".into());
    ctx.skip_mcp = false;
    ctx.orchestrator_port = Some(37123);
    ctx.orchestrator_token = Some("t".to_string());
    ctx.shared_mcp_urls.insert(
        "shared".to_string(),
        "http://127.0.0.1:3100/mcp".to_string(),
    );
    ctx.workspace_mcp_servers
        .insert("ws".to_string(), serde_json::json!({ "command": "node" }));
    ctx.workspace_mcp_servers
        .insert("no-transport".to_string(), serde_json::json!({}));
    ctx.hub_covered_mcp_servers = vec!["hubbed".to_string()];
    let adapter = CodexAdapter::new();

    let mut normal = Vec::new();
    adapter.push_mcp_overrides(&mut normal, &ctx);
    assert!(!normal
        .iter()
        .any(|arg| arg.contains("default_tools_approval_mode")));

    ctx.yolo_mode = true;
    let mut yolo = Vec::new();
    adapter.push_mcp_overrides(&mut yolo, &ctx);
    for name in ["ccpanes", "user-tool", "shared", "ws"] {
        let index = yolo.iter().position(|arg| *arg == approve(name));
        assert!(
            index.is_some_and(|i| yolo[i - 1] == "-c"),
            "{name}: {yolo:?}"
        );
    }
    // 没有传输方式的、被 hub 接管而禁用的，都不能凭空造段
    for name in ["no-transport", "hubbed"] {
        assert!(
            !yolo.iter().any(|arg| *arg == approve(name)),
            "{name}: {yolo:?}"
        );
    }
    assert_eq!(
        yolo.iter()
            .filter(|arg| **arg == approve("ccpanes"))
            .count(),
        1
    );
}

#[test]
fn yolo_auto_approve_skips_servers_disabled_by_isolation() {
    let account = tempdir().unwrap();
    fs::write(
        account.path().join("config.toml"),
        "[mcp_servers.kept]\ncommand = \"x\"\n[mcp_servers.blocked]\ncommand = \"y\"\n",
    )
    .unwrap();
    let mut ctx = login_account_context(account.path());
    ctx.executable_override = Some("codex".into());
    ctx.skip_mcp = false;
    ctx.yolo_mode = true;
    ctx.disable_unlisted_mcp_servers = true;
    ctx.allowed_mcp_server_ids = vec!["kept".to_string()];

    let args = CodexAdapter::new().build_command(&ctx).unwrap().args;

    assert!(args.iter().any(|arg| *arg == approve("kept")), "{args:?}");
    assert!(
        !args.iter().any(|arg| *arg == approve("blocked")),
        "{args:?}"
    );
    assert!(args
        .iter()
        .any(|arg| arg == "mcp_servers.blocked.enabled=false"));
}

/// 只写审批模式、又没有 command/url 的段会让 Codex 直接启动失败，所以名字必须来自它真正加载的配置。
#[test]
fn yolo_auto_approve_follows_the_config_codex_will_load() {
    let write = |name: &str| {
        let dir = tempdir().unwrap();
        let config = format!("[mcp_servers.{name}]\ncommand = \"x\"\n");
        fs::write(dir.path().join("config.toml"), config).unwrap();
        dir
    };
    let (account, custom) = (write("account-tool"), write("custom-tool"));
    let mut ctx = login_account_context(account.path());
    ctx.executable_override = Some("codex".into());
    ctx.skip_mcp = false;
    ctx.yolo_mode = true;
    let approved = |ctx: &CliAdapterContext, name: &str| {
        let mut args = Vec::new();
        CodexAdapter::new().push_mcp_overrides(&mut args, ctx);
        args.contains(&approve(name))
    };
    assert!(approved(&ctx, "account-tool"));

    ctx.adapter_options.insert(
        crate::SESSION_HOME_OPTION.to_string(),
        serde_json::json!(custom.path()),
    );
    assert!(approved(&ctx, "custom-tool"));
    assert!(!approved(&ctx, "account-tool"));

    // 包装命令可能自己改 CODEX_HOME。
    ctx.executable_override = Some("/opt/bin/my-codex-launcher".into());
    assert!(!approved(&ctx, "custom-tool"));
    ctx.executable_override = Some("/opt/bin/codex".into());
    assert!(approved(&ctx, "custom-tool"));
}
