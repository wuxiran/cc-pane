use super::*;
use crate::services::remote_workspace::open;
use cc_cli_adapters::remote_workspace::MARKER_FILE;

fn tools(machines: &str) -> anyhow::Result<RemoteTools> {
    let data = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join("ssh-machines.json"), machines).unwrap();
    std::fs::write(
        workspace.path().join(MARKER_FILE),
        r#"{"machineId":"m1","machineName":"gpu","path":"/srv/app"}"#,
    )
    .unwrap();
    open(data.path(), workspace.path())
}

const MACHINE: &str = r#"{"machines":[{"id":"m1","name":"gpu","host":"127.0.0.1","port":1,
"authMethod":"agent","createdAt":"","updatedAt":""}]}"#;

#[test]
fn speaks_mcp_without_touching_the_network_until_a_tool_runs() {
    let tools = tools(MACHINE).unwrap();
    let call = |body: &str| handle(&tools, body);
    let init = call(r#"{"id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#)
        .unwrap();
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    assert!(call(r#"{"method":"notifications/initialized"}"#).is_none());
    assert_eq!(
        call(r#"{"id":2,"method":"nope"}"#).unwrap()["error"]["code"],
        -32601
    );
    // 越界路径在连接之前就被拒绝
    let outside = call(
        r#"{"id":3,"method":"tools/call","params":{"name":"read","arguments":{"path":"/etc/passwd"}}}"#,
    )
    .unwrap();
    assert_eq!(outside["result"]["isError"], true);
    assert!(outside["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("outside the project root"));
}

#[test]
fn removed_machine_is_reported() {
    let error = tools(r#"{"machines":[]}"#).err().unwrap();
    assert!(error.to_string().contains("gpu"));
}
