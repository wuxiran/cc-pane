use super::*;

fn remote() -> WechatRemote {
    WechatRemote {
        target: "me@10.0.0.5".into(),
        ssh_port: Some(2222),
        identity_file: Some("/keys/id_ed25519".into()),
        remote_port: 3120,
    }
}

#[test]
fn ssh_args_round_trip() {
    let args = build_ssh_args(&remote(), 3121);
    assert!(args.contains(&"127.0.0.1:3121:127.0.0.1:3120".to_string()));
    assert_eq!(args.last().map(String::as_str), Some("me@10.0.0.5"));
    assert_eq!(parse_ssh_args(&args), Some(remote()));
}

#[test]
fn parses_hand_written_tunnel() {
    // 用户机器上现有的手配隧道：别名 + 默认 ssh 端口
    let args: Vec<String> =
        "-N -o BatchMode=yes -o ExitOnForwardFailure=yes -L 127.0.0.1:3102:127.0.0.1:3100 win-box"
            .split(' ')
            .map(str::to_string)
            .collect();
    let parsed = parse_ssh_args(&args).unwrap();
    assert_eq!(parsed.target, "win-box");
    assert_eq!(parsed.remote_port, 3100);
    assert_eq!(parsed.ssh_port, None);
}

#[test]
fn classify_modes() {
    let mut config = SharedMcpServerConfig {
        command: "C:\\Program Files\\CC-Panes\\binaries\\cc-wechat-mcp.exe".into(),
        args: vec![],
        env: HashMap::new(),
        shared: true,
        port: 3120,
        bridge_mode: BridgeMode::NativeHttp,
        remote: None,
    };
    assert_eq!(classify(&config).0, WechatMode::Local);
    config.command = "/usr/bin/ssh".into();
    config.args = build_ssh_args(&remote(), 3120);
    assert_eq!(classify(&config), (WechatMode::Remote, Some(remote())));
    config.command = "node".into();
    assert_eq!(classify(&config).0, WechatMode::Custom);
}

#[test]
fn rejects_option_injection() {
    let mut bad = remote();
    bad.target = "-oProxyCommand=calc".into();
    assert!(validate_remote(bad).is_err());
    let mut spaced = remote();
    spaced.target = "a b".into();
    assert!(validate_remote(spaced).is_err());
    let mut key = remote();
    key.identity_file = Some("-oFoo".into());
    assert!(validate_remote(key).is_err());
    let mut trimmed = remote();
    trimmed.target = "  host  ".into();
    trimmed.identity_file = Some("  ".into());
    let ok = validate_remote(trimmed).unwrap();
    assert_eq!(ok.target, "host");
    assert_eq!(ok.identity_file, None);
}

#[test]
fn reads_json_and_sse_tool_results() {
    let json = r#"{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"{\"ok\":true,\"pid\":7}"}]}}"#;
    assert_eq!(tool_result_json(json).unwrap()["pid"], 7);
    let sse = format!("event: message\ndata: {json}\n\n");
    assert_eq!(tool_result_json(&sse).unwrap()["ok"], true);
    let err = r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32601,"message":"no such tool"}}"#;
    assert_eq!(tool_result_json(err).unwrap_err(), "no such tool");
}
