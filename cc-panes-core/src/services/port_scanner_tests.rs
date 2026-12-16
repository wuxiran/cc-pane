use super::*;
use std::net::TcpListener;

#[test]
fn detects_own_listening_socket() {
    // 绑定一个临时端口监听，验证扫描器能拿到当前进程 + 该端口
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind random port");
    let port = listener.local_addr().expect("local_addr").port();
    let self_pid = std::process::id();

    let listening = PortScanner::list_listening().expect("scan");
    let hit = listening
        .iter()
        .find(|s| s.pid == self_pid && s.port == port);
    assert!(
        hit.is_some(),
        "expected to find self pid {} on port {} in scan results (got {} entries)",
        self_pid,
        port,
        listening.len()
    );
    drop(listener);
}

#[test]
fn find_by_ports_filters_correctly() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let other_port = if port == 65535 { 1024 } else { port + 1 };

    let hits = PortScanner::find_by_ports(&[port, other_port]).expect("scan");
    assert!(
        hits.iter().any(|s| s.port == port),
        "should hit bound port {}",
        port
    );
    drop(listener);
}

#[test]
fn list_listening_for_pids_filters_by_pid() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let self_pid = std::process::id();
    let mut set = HashSet::new();
    set.insert(self_pid);
    let hits = PortScanner::list_listening_for_pids(&set).expect("scan");
    assert!(hits.iter().all(|s| s.pid == self_pid));
    assert!(
        hits.iter().any(|s| s.port == port),
        "should find own listener at {}",
        port
    );
    drop(listener);
}
