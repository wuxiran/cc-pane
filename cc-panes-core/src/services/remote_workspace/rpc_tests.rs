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

fn server() -> Server {
    Server::new(tools(MACHINE).unwrap())
}

fn call(server: &Server, body: &str) -> Option<Value> {
    let mut response = None;
    server.answer(server.accept(body)?, |value| response = Some(value));
    response
}

const RUN: &str = r#"{"id":7,"method":"tools/call","params":{"name":"run","arguments":{}}}"#;

#[test]
fn speaks_mcp_without_touching_the_network_until_a_tool_runs() {
    let server = server();
    let call = |body: &str| call(&server, body);
    let init = call(r#"{"id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#)
        .unwrap();
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    assert!(call(r#"{"method":"notifications/initialized"}"#).is_none());
    assert_eq!(
        call(r#"{"id":2,"method":"nope"}"#).unwrap()["error"]["code"],
        -32601
    );
    assert_eq!(call("not json").unwrap()["error"]["code"], -32700);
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
    assert!(server.running().is_empty());
}

#[test]
fn a_cancel_notification_reaches_only_the_request_it_names() {
    let server = server();
    let first = server.accept(RUN).unwrap();
    let second = server.accept(&RUN.replace("7", "8")).unwrap();
    let cancel = |id: &str| {
        let line =
            format!(r#"{{"method":"notifications/cancelled","params":{{"requestId":{id}}}}}"#);
        assert!(server.accept(&line).is_none());
    };
    cancel("99");
    cancel("\"7\"");
    assert!(!first.cancel.is_cancelled() && !second.cancel.is_cancelled());
    cancel("7");
    assert!(first.cancel.is_cancelled() && !second.cancel.is_cancelled());
    // 已取消的请求不再回应，没取消的照常
    let mut sent = Vec::new();
    server.answer(first, |value| sent.push(value));
    server.answer(second, |value| sent.push(value));
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["id"], 8);
}

#[test]
fn shutdown_cancels_running_calls_and_waits_for_them() {
    let server = std::sync::Arc::new(server());
    let request = server.accept(RUN).unwrap();
    let flag = request.cancel.clone();
    let worker = {
        let server = server.clone();
        std::thread::spawn(move || {
            while !request.cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(100));
            server.answer(request, |_| {});
        })
    };
    server.shutdown(Duration::from_secs(10));
    assert!(flag.is_cancelled());
    assert!(server.running().is_empty());
    worker.join().unwrap();

    // 卡住的调用不会让退出无限等下去
    let _stuck = server.accept(RUN).unwrap();
    let started = std::time::Instant::now();
    server.shutdown(Duration::from_millis(50));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn removed_machine_is_reported() {
    let error = tools(r#"{"machines":[]}"#).err().unwrap();
    assert!(error.to_string().contains("gpu"));
}
