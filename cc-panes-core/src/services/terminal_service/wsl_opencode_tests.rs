use super::*;

fn inputs<'a>(
    env: &'a HashMap<String, String>,
    shared: &'a HashMap<String, String>,
    workspace: &'a [(String, String)],
    windows_host: Option<&'a str>,
    options: &'a HashMap<String, Value>,
) -> WslOpencodeInputs<'a> {
    WslOpencodeInputs {
        session_id: "wsl-oc",
        project_path: "/home/u/proj",
        workspace_path: None,
        provider: None,
        adapter_options: options,
        resume_id: None,
        append_system_prompt: Some("prompt-marker"),
        initial_prompt: None,
        yolo_mode: false,
        skip_ccpanes_mcp: false,
        env_vars: env,
        windows_host,
        shared_mcp_urls: shared,
        workspace_http_servers: workspace,
        data_dir: std::env::temp_dir(),
    }
}

#[test]
fn context_carries_mcp_prompt_and_drops_unreachable_loopback_entries() {
    let env = HashMap::from([
        ("CC_PANES_API_PORT".to_string(), "41900".to_string()),
        ("CC_PANES_API_TOKEN".to_string(), "tok".to_string()),
        ("CC_PANES_LAUNCH_ID".to_string(), "launch-1".to_string()),
    ]);
    let shared = HashMap::from([
        (
            "bridge".to_string(),
            "http://127.0.0.1:5000/mcp".to_string(),
        ),
        (
            "remote".to_string(),
            "https://remote.example/mcp".to_string(),
        ),
    ]);
    let workspace = vec![("ws".to_string(), "http://localhost:6000/mcp".to_string())];
    let options = HashMap::new();

    let ctx = wsl_opencode_context(inputs(
        &env,
        &shared,
        &workspace,
        Some("172.20.0.1"),
        &options,
    ));
    assert_eq!(ctx.orchestrator_port, Some(41900));
    assert_eq!(ctx.launch_id.as_deref(), Some("launch-1"));
    assert_eq!(ctx.shared_mcp_urls.len(), 2);
    assert!(ctx.workspace_mcp_servers.contains_key("ws"));
    assert_eq!(ctx.append_system_prompt.as_deref(), Some("prompt-marker"));
    assert!(ctx.skill_mount_paths.is_empty());
    assert!(!ctx.disable_unlisted_mcp_servers);

    // 没有可达的 Windows 主机：回环条目与 ccpanes 都不注入，远程照常
    let ctx = wsl_opencode_context(inputs(&env, &shared, &workspace, None, &options));
    assert_eq!(ctx.orchestrator_port, None);
    assert_eq!(
        ctx.shared_mcp_urls.keys().collect::<Vec<_>>(),
        vec!["remote"]
    );
    assert!(ctx.workspace_mcp_servers.is_empty());
}

#[test]
fn adapter_output_is_rewritten_for_the_guest() {
    let data = tempfile::tempdir().unwrap();
    let env = HashMap::from([
        ("CC_PANES_API_PORT".to_string(), "41900".to_string()),
        ("CC_PANES_API_TOKEN".to_string(), "tok".to_string()),
    ]);
    let shared = HashMap::from([(
        "bridge".to_string(),
        "http://127.0.0.1:5000/mcp".to_string(),
    )]);
    let options = HashMap::new();
    let mut inputs = inputs(&env, &shared, &[], Some("172.20.0.1"), &options);
    inputs.data_dir = data.path().to_path_buf();
    let ctx = wsl_opencode_context(inputs);

    let path = cc_cli_adapters::OpenCodeAdapter::new()
        .write_wsl_session_config(&ctx)
        .unwrap()
        .expect("config written");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let host_root = data.path().to_string_lossy().into_owned();
    let to_wsl = |host: &str| {
        // 模拟真正的转换：Windows 主机路径的反斜杠在 guest 里是 /
        host.strip_prefix(&host_root)
            .map(|rest| format!("/mnt/c/data{}", rest.replace('\\', "/")))
    };
    rewrite_opencode_config_for_wsl(&mut config, &to_wsl, Some("172.20.0.1")).unwrap();

    assert!(config["instructions"][0]
        .as_str()
        .unwrap()
        .starts_with("/mnt/c/data/"));
    assert_eq!(config["mcp"]["bridge"]["url"], "http://172.20.0.1:5000/mcp");
    assert!(config["mcp"]["ccpanes"]["url"]
        .as_str()
        .unwrap()
        .starts_with("http://172.20.0.1:41900/mcp"));
    assert!(
        config.get("skills").is_none(),
        "skills go through the prompt in WSL"
    );

    let fail = |_: &str| None;
    assert!(rewrite_opencode_config_for_wsl(&mut config, &fail, None).is_err());
}

/// WSL 会话的 YOLO 与供应商都写进每会话配置（启动参数里没有），所以 `launch_args`
/// 不把它们算作已丢弃。
#[test]
fn session_config_carries_yolo_permission_and_managed_provider() {
    let data = tempfile::tempdir().unwrap();
    let env = HashMap::new();
    let shared = HashMap::new();
    let options = HashMap::new();
    let provider = cc_cli_adapters::CliProvider {
        id: "p".to_string(),
        name: "P".to_string(),
        provider_type: "opencode".to_string(),
        api_key: Some("wsl-test-secret".to_string()),
        base_url: Some("https://provider.example.test/v1".to_string()),
        ..Default::default()
    };
    let mut inputs = inputs(&env, &shared, &[], None, &options);
    inputs.provider = Some(&provider);
    inputs.yolo_mode = true;
    inputs.data_dir = data.path().to_path_buf();
    let path = cc_cli_adapters::OpenCodeAdapter::new()
        .write_wsl_session_config(&wsl_opencode_context(inputs))
        .unwrap()
        .expect("session config");
    let config: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(
        config["provider"]["opencode"]["options"]["baseURL"],
        "https://provider.example.test/v1"
    );
    assert_eq!(config["permission"], "allow");
}
