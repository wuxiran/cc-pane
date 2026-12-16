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
#[path = "runner_stop_tests.rs"]
mod tests;
