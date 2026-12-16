use super::*;
use crate::repository::Database;
use std::net::TcpListener;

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
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let claim = PortClaim {
        id: 0,
        instance_id: Some(inst.id.clone()),
        pid,
        port,
        protocol: "tcp".into(),
        listen_addr: None,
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
