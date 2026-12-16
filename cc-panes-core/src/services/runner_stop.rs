//! A stop request must survive a database becoming read-only after signalling.
//! Write the request first. A later refresh or retry can reconcile the exit
//! without ever sending a signal to a process whose identity is uncertain.
use super::*;
use crate::utils::process_alive::process_alive;
use serde_json::{json, Value};

pub(super) fn registration_identity(pid: u32) -> Option<Value> {
    let mut sys = System::new();
    let pid = Pid::from_u32(pid);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing(),
    );
    let start = sys.process(pid)?.start_time();
    (start != 0).then(|| json!({"rootStartedAt": start}))
}

pub(super) fn pending_pids(inst: &RunnerInstance) -> Result<Option<Vec<u32>>, String> {
    inst.metadata
        .as_ref()
        .and_then(|m| m.get("pendingStopPids"))
        .map(|pids| serde_json::from_value(pids.clone()).map_err(|e| e.to_string()))
        .transpose()
}

enum Root {
    Same(u64),
    Gone,
    Unknown,
}

fn observe(inst: &RunnerInstance) -> Root {
    if !process_alive(inst.root_pid) {
        return Root::Gone;
    }
    let expected = inst
        .metadata
        .as_ref()
        .and_then(|v| v["rootStartedAt"].as_u64());
    let current = registration_identity(inst.root_pid).and_then(|v| v["rootStartedAt"].as_u64());
    match (expected, current) {
        (Some(a), Some(b)) if a == b => Root::Same(a),
        _ => Root::Unknown,
    }
}

/// Whether a socket can be the claimed listener, if that outlived its process.
/// A port number alone is not enough: unrelated programs commonly use the same
/// number over UDP, or over TCP on another local address.
fn occupies(socket: &ListeningSocket, claim: &PortClaim) -> bool {
    let transport = |protocol: &str| protocol.trim_end_matches('6').to_string();
    socket.port == claim.port
        && transport(&socket.protocol) == transport(&claim.protocol)
        && claim
            .listen_addr
            .as_ref()
            .is_none_or(|addr| *addr == socket.listen_addr)
}

impl RunnerService {
    pub fn kill_instance(&self, instance_id: &str) -> Result<bool, String> {
        let inst = self
            .repo
            .get_instance(instance_id)?
            .ok_or_else(|| format!("RunnerInstance not found: {instance_id}"))?;
        if inst.status != RunnerInstanceStatus::Running
            || inst.root_pid == std::process::id()
            || inst.root_pid == 0
        {
            return Ok(false);
        }
        let previous = pending_pids(&inst)?;
        let start = match observe(&inst) {
            Root::Same(start) => start,
            Root::Gone => {
                if let Some(pids) = previous {
                    self.reconcile_stop(&inst, &pids)?;
                }
                return Ok(false);
            }
            Root::Unknown => return Err("runner process identity unknown or changed".into()),
        };
        let mut pids = self.descendant_pids_including_root(inst.root_pid);
        pids.extend(previous.into_iter().flatten());
        let mut pids: Vec<_> = pids.into_iter().collect();
        pids.sort_unstable();
        if !self.repo.prepare_stop(&inst, &pids)? {
            return Err("runner changed while preparing to stop".to_string());
        }
        let signalled = self
            .process_monitor
            .kill_registered_process(inst.root_pid, start)
            .map_err(|e| e.to_string())?;
        if signalled {
            self.refresh_port_claims(instance_id)?;
        }
        Ok(signalled)
    }

    /// Only reconcile a recorded request. A missing root alone is not evidence:
    /// its former children may have been reparented, or a listener may remain.
    pub(super) fn reconcile_stop(
        &self,
        inst: &RunnerInstance,
        pids: &[u32],
    ) -> Result<Vec<PortClaim>, String> {
        let claims = self.repo.list_claims_by_instance(&inst.id)?;
        if !matches!(observe(inst), Root::Gone)
            || pids.iter().any(|&pid| process_alive(pid))
            || claims.iter().any(|c| process_alive(c.pid))
        {
            return Ok(claims);
        }
        let ports: Vec<_> = claims.iter().map(|c| c.port).collect();
        if !ports.is_empty() {
            let sockets = PortScanner::find_by_ports(&ports)?;
            if claims
                .iter()
                .any(|c| sockets.iter().any(|s| occupies(s, c)))
            {
                return Ok(claims);
            }
        }
        if !self.repo.finish_stop(inst, &Self::now())? {
            return self.repo.list_claims_by_instance(&inst.id);
        }
        Ok(Vec::new())
    }
}

#[cfg(all(test, unix))]
mod tests {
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
}
