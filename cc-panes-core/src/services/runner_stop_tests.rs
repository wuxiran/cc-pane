use super::*;
use crate::repository::Database;
use std::net::{TcpListener, UdpSocket};

#[test]
fn retry_reconciles_only_confirmed_exit_and_clears_claims_atomically() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let repo = Arc::new(RunnerRepository::new(db.clone()));
    let service = RunnerService::new(repo.clone(), Arc::new(ProcessMonitorService::new()));
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    let inst = service
        .register_instance(
            None, "/project", None, None, pid, "local", "true", "/project",
        )
        .unwrap();
    // Missing wrapper alone is not proof of a completed stop.
    service.refresh_port_claims(&inst.id).unwrap();
    let running = || repo.get_instance(&inst.id).unwrap().unwrap();
    assert_eq!(running().status, RunnerInstanceStatus::Running);
    // An unrelated UDP socket on the same port number stays open throughout;
    // it must not be mistaken for the claimed TCP listener.
    let (listener, port, _unrelated_udp) = loop {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        if let Ok(udp) = UdpSocket::bind(("127.0.0.1", port)) {
            break (listener, port, udp);
        }
    };
    let claim = PortClaim {
        id: 0,
        instance_id: Some(inst.id.clone()),
        pid,
        port,
        protocol: "tcp".into(),
        listen_addr: Some("127.0.0.1".into()),
        detected_at: "t".into(),
    };
    repo.replace_port_claims_for_instance(&inst.id, &[claim])
        .unwrap();
    assert!(repo.prepare_stop(&inst, &[pid]).unwrap());
    assert_eq!(
        service.refresh_port_claims(&inst.id).unwrap().len(),
        1,
        "listener still present"
    );
    drop(listener);
    // Children that parallel tests are spawning right now hold a copy of the
    // listening socket until they exec, so it can outlive the drop.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while PortScanner::find_by_ports(&[port])
        .unwrap()
        .iter()
        .any(|s| s.protocol == "tcp" && s.listen_addr == "127.0.0.1")
    {
        assert!(
            std::time::Instant::now() < deadline,
            "listener never closed"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(repo
        .prepare_stop(&running(), &[pid, std::process::id()])
        .unwrap());
    assert_eq!(
        service.refresh_port_claims(&inst.id).unwrap().len(),
        1,
        "descendant still alive"
    );
    assert!(repo.prepare_stop(&running(), &[pid]).unwrap());
    db.connection().unwrap().execute_batch("CREATE TRIGGER block_cleanup BEFORE DELETE ON port_claims BEGIN SELECT RAISE(ABORT, 'blocked'); END;").unwrap();
    assert!(service.refresh_port_claims(&inst.id).is_err());
    assert_eq!(running().status, RunnerInstanceStatus::Running);
    assert_eq!(repo.list_claims_by_instance(&inst.id).unwrap().len(), 1);
    db.connection()
        .unwrap()
        .execute_batch("DROP TRIGGER block_cleanup")
        .unwrap();
    assert!(service.refresh_port_claims(&inst.id).unwrap().is_empty());
    assert_eq!(running().status, RunnerInstanceStatus::Exited);
    assert!(repo.list_claims_by_instance(&inst.id).unwrap().is_empty());
}

#[test]
fn only_a_matching_transport_and_address_can_be_the_claimed_listener() {
    let claim = |addr: Option<&str>| PortClaim {
        id: 0,
        instance_id: None,
        pid: 1,
        port: 5173,
        protocol: "tcp".into(),
        listen_addr: addr.map(Into::into),
        detected_at: "t".into(),
    };
    let socket = |protocol: &str, addr: &str, port| ListeningSocket {
        pid: 2,
        port,
        protocol: protocol.into(),
        listen_addr: addr.into(),
    };
    let local = claim(Some("127.0.0.1"));
    assert!(occupies(&socket("tcp", "127.0.0.1", 5173), &local));
    assert!(!occupies(&socket("udp", "127.0.0.1", 5173), &local));
    assert!(!occupies(&socket("tcp6", "2001:db8::1", 5173), &local));
    assert!(!occupies(&socket("tcp", "127.0.0.1", 5174), &local));
    // Without a recorded address any listener on the port may still be it.
    assert!(occupies(&socket("tcp6", "::1", 5173), &claim(None)));
}
