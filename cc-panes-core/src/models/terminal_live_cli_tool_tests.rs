use super::{CliTool, CreateSessionRequest};

fn parse(extra: serde_json::Value) -> Result<CreateSessionRequest, serde_json::Error> {
    let mut value = serde_json::json!({
        "projectPath": "/tmp/project",
        "cols": 80,
        "rows": 24,
    });
    value
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value(value)
}

#[test]
fn known_cli_id_is_accepted() {
    let request = parse(serde_json::json!({ "cliTool": "codex" })).unwrap();
    assert_eq!(request.cli_tool, CliTool::Codex);
    assert_eq!(request.effective_cli_tool(), CliTool::Codex);
}

/// 老客户端只发 `launchClaude`：缺字段 / null / 空串 / "none" 都要照旧落到 Claude。
#[test]
fn absent_or_empty_cli_tool_with_launch_claude_still_means_claude() {
    for extra in [
        serde_json::json!({ "launchClaude": true }),
        serde_json::json!({ "launchClaude": true, "cliTool": null }),
        serde_json::json!({ "launchClaude": true, "cliTool": "" }),
        serde_json::json!({ "launchClaude": true, "cliTool": "none" }),
    ] {
        let request = parse(extra.clone()).unwrap();
        assert_eq!(request.cli_tool, CliTool::None, "{extra}");
        assert_eq!(request.effective_cli_tool(), CliTool::Claude, "{extra}");
    }
    let plain_shell = parse(serde_json::json!({})).unwrap();
    assert_eq!(plain_shell.effective_cli_tool(), CliTool::None);
}

/// 旧 daemon 收到新 UI 的新 CLI：必须报错，不能静默启动成 Claude。
#[test]
fn unknown_cli_id_in_live_request_is_rejected_not_claude() {
    let error = parse(serde_json::json!({
        "launchClaude": true,
        "cliTool": "some-future-cli",
    }))
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("unknown CLI tool 'some-future-cli'"),
        "unexpected error: {error}"
    );
    assert!(
        error.contains("older than the UI"),
        "unexpected error: {error}"
    );
}

/// 序列化对称：`CliTool::None` 写成 "none"，再读回仍是 None（daemon_client → daemon 往返）。
#[test]
fn serialized_request_round_trips_through_strict_parser() {
    for cli_tool in CliTool::ALL {
        let mut request = parse(serde_json::json!({ "launchClaude": true })).unwrap();
        request.cli_tool = *cli_tool;
        let json = serde_json::to_value(&request).unwrap();
        let back: CreateSessionRequest = serde_json::from_value(json).unwrap();
        assert_eq!(back.cli_tool, *cli_tool);
    }
}
