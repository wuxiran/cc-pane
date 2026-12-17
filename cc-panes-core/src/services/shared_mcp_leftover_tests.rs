use super::*;
use std::collections::HashMap;

fn config(mode: BridgeMode, command: &str, args: &[&str], port: u16) -> SharedMcpServerConfig {
    SharedMcpServerConfig {
        command: command.into(),
        args: args.iter().map(|a| a.to_string()).collect(),
        env: HashMap::new(),
        shared: true,
        port,
        bridge_mode: mode,
        remote: None,
    }
}

#[test]
fn proxy_leftover_is_recognised_only_with_the_exact_invocation() {
    let memory = config(
        BridgeMode::McpProxy,
        "/opt/bin/cc-memory-mcp",
        &["--db-path", "/d/memory.db"],
        3101,
    );
    let listener = "node /Users/me/.npm/_npx/53fe/node_modules/.bin/mcp-proxy --port 3101 -- /opt/bin/cc-memory-mcp --db-path /d/memory.db";
    assert!(is_our_listener(listener, &memory));
    assert!(is_our_listener(
        "mcp-proxy --port 3101 -- /opt/bin/cc-memory-mcp --db-path /d/memory.db",
        &memory
    ));
    // 旧路径（配置已经改了）、别的端口、名字只是后缀相同：都不算
    assert!(!is_our_listener(
        &listener.replace("/opt/bin", "/old/bin"),
        &memory
    ));
    assert!(!is_our_listener(&listener.replace("3101", "3102"), &memory));
    assert!(!is_our_listener(
        &listener.replace("/mcp-proxy", "/my-mcp-proxy"),
        &memory
    ));
}

#[test]
fn a_hand_made_ssh_tunnel_on_the_same_port_is_left_alone() {
    let wechat = config(
        BridgeMode::NativeHttp,
        "/usr/bin/ssh",
        &[
            "-N",
            "-o",
            "BatchMode=yes",
            "-L",
            "127.0.0.1:3102:127.0.0.1:3100",
            "win-lan",
        ],
        3102,
    );
    assert!(is_our_listener(
        "/usr/bin/ssh -N -o BatchMode=yes -L 127.0.0.1:3102:127.0.0.1:3100 win-lan",
        &wechat
    ));
    assert!(!is_our_listener(
        "ssh -f -N -o ExitOnForwardFailure=yes -L 127.0.0.1:3102:127.0.0.1:3100 win-lan",
        &wechat
    ));
}

#[test]
fn descendants_walk_the_whole_tree() {
    let pairs = [(10, 1), (11, 10), (12, 11), (13, 1), (14, 12)];
    assert_eq!(descendants(10, &pairs), vec![10, 11, 12, 14]);
    assert_eq!(descendants(13, &pairs), vec![13]);
}

#[cfg(unix)]
#[test]
fn reclaim_kills_our_leftover_listener_and_its_children() {
    use std::time::{Duration, Instant};
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = tempfile::tempdir().unwrap();
    let child_pid_file = dir.path().join("child.pid");
    let script = format!(
        "import socket,subprocess,time;s=socket.socket();s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1);s.bind(('127.0.0.1',{port}));s.listen();p=subprocess.Popen(['sleep','30']);open('{}','w').write(str(p.pid));time.sleep(30)",
        child_pid_file.display()
    );
    let leftover = config(BridgeMode::NativeHttp, "python3", &["-c", &script], port);
    // 模拟孤儿：和 server 的启动命令一模一样，但不归任何服务管
    let mut orphan = std::process::Command::new("python3")
        .args(["-c", &script])
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while (!child_pid_file.exists() || unix::listeners(port).is_empty())
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(50));
    }
    let grandchild: i32 = std::fs::read_to_string(&child_pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    reclaim("leftover", &leftover);

    assert!(orphan.wait().is_ok(), "listener must be gone");
    assert!(unix::listeners(port).is_empty(), "port must be free again");
    let deadline = Instant::now() + Duration::from_secs(3);
    // SAFETY: signal 0 only probes existence.
    while unsafe { libc::kill(grandchild, 0) } == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_ne!(
        unsafe { libc::kill(grandchild, 0) },
        0,
        "child of the leftover must be gone too"
    );
}

#[cfg(unix)]
#[test]
fn reclaim_does_not_touch_a_foreign_listener() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let script = format!("import socket,time;s=socket.socket();s.bind(('127.0.0.1',{port}));s.listen();time.sleep(30)");
    let mut foreign = std::process::Command::new("python3")
        .args(["-c", &script])
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while unix::listeners(port).is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let ours = config(
        BridgeMode::NativeHttp,
        "python3",
        &["-c", "something else"],
        port,
    );
    reclaim("ours", &ours);
    assert!(
        foreign.try_wait().unwrap().is_none(),
        "a process we did not start must survive"
    );
    let _ = foreign.kill();
    let _ = foreign.wait();
}
