use crate::models::{PortClaim, RunnerInstance, RunnerInstanceStatus, RunnerProfile};
use crate::repository::Database;
use rusqlite::params;
use rusqlite::TransactionBehavior;
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;
use tracing::error;

/// Runner Registry 数据访问层
pub struct RunnerRepository {
    db: Arc<Database>,
}

impl RunnerRepository {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    // ============ RunnerProfile ============

    /// 新建或更新启动配置（按 (project_path, name) UNIQUE，提供 id 则按 id 更新）
    pub fn upsert_profile(&self, profile: &RunnerProfile) -> Result<(), String> {
        self.db.write(|conn| {
            let env_json = serde_json::to_string(&profile.env).map_err(|e| e.to_string())?;
            let ports_json =
                serde_json::to_string(&profile.expected_ports).map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO runner_profiles
                    (id, project_path, workspace_name, name, command, cwd, runtime_kind,
                     wsl_distro, ssh_machine_id, env_json, expected_ports_json, tool_hint,
                     last_started_at, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                 ON CONFLICT(id) DO UPDATE SET
                    project_path = excluded.project_path,
                    workspace_name = excluded.workspace_name,
                    name = excluded.name,
                    command = excluded.command,
                    cwd = excluded.cwd,
                    runtime_kind = excluded.runtime_kind,
                    wsl_distro = excluded.wsl_distro,
                    ssh_machine_id = excluded.ssh_machine_id,
                    env_json = excluded.env_json,
                    expected_ports_json = excluded.expected_ports_json,
                    tool_hint = excluded.tool_hint,
                    last_started_at = excluded.last_started_at,
                    updated_at = excluded.updated_at",
                params![
                    profile.id,
                    profile.project_path,
                    profile.workspace_name,
                    profile.name,
                    profile.command,
                    profile.cwd,
                    profile.runtime_kind,
                    profile.wsl_distro,
                    profile.ssh_machine_id,
                    env_json,
                    ports_json,
                    profile.tool_hint,
                    profile.last_started_at,
                    profile.created_at,
                    profile.updated_at,
                ],
            )
            .map_err(|e| {
                error!(table = "runner_profiles", err = %e, "upsert failed");
                e.to_string()
            })?;
            Ok(())
        })
    }

    pub fn get_profile(&self, id: &str) -> Result<Option<RunnerProfile>, String> {
        self.db.read(|conn| {
            let result = conn.query_row(
                "SELECT id, project_path, workspace_name, name, command, cwd, runtime_kind,
                        wsl_distro, ssh_machine_id, env_json, expected_ports_json, tool_hint,
                        last_started_at, created_at, updated_at
                 FROM runner_profiles WHERE id = ?1",
                params![id],
                Self::map_profile_row,
            );
            match result {
                Ok(profile) => Ok(Some(profile)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => {
                    error!(table = "runner_profiles", err = %e, "get failed");
                    Err(e.to_string())
                }
            }
        })
    }

    pub fn list_profiles_by_project(
        &self,
        project_path: &str,
    ) -> Result<Vec<RunnerProfile>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, project_path, workspace_name, name, command, cwd, runtime_kind,
                            wsl_distro, ssh_machine_id, env_json, expected_ports_json, tool_hint,
                            last_started_at, created_at, updated_at
                     FROM runner_profiles
                     WHERE project_path = ?1
                     ORDER BY COALESCE(last_started_at, created_at) DESC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![project_path], Self::map_profile_row)
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            Ok(rows)
        })
    }

    /// 按 workspace_name 列出该工作空间下所有 profile（供 list_workspace_port_reservations 用）
    pub fn list_profiles_by_workspace(
        &self,
        workspace_name: &str,
    ) -> Result<Vec<RunnerProfile>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, project_path, workspace_name, name, command, cwd, runtime_kind,
                            wsl_distro, ssh_machine_id, env_json, expected_ports_json, tool_hint,
                            last_started_at, created_at, updated_at
                     FROM runner_profiles
                     WHERE workspace_name = ?1
                     ORDER BY project_path, name",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![workspace_name], Self::map_profile_row)
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            Ok(rows)
        })
    }

    pub fn delete_profile(&self, id: &str) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute("DELETE FROM runner_profiles WHERE id = ?1", params![id])
                .map_err(|e| {
                    error!(table = "runner_profiles", err = %e, "delete failed");
                    e.to_string()
                })?;
            Ok(())
        })
    }

    pub fn touch_profile_last_started(&self, id: &str, when: &str) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute(
                "UPDATE runner_profiles SET last_started_at = ?1, updated_at = ?1 WHERE id = ?2",
                params![when, id],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    // ============ RunnerInstance ============

    pub fn record_instance_start(&self, instance: &RunnerInstance) -> Result<(), String> {
        self.db.write(|conn| {
            let metadata = instance
                .metadata
                .as_ref()
                .map(|v| serde_json::to_string(v).unwrap_or_default());
            conn.execute(
                "INSERT INTO runner_instances
                    (id, profile_id, project_path, workspace_name, session_id, root_pid,
                     runtime_kind, command, cwd, started_at, status, metadata)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    instance.id,
                    instance.profile_id,
                    instance.project_path,
                    instance.workspace_name,
                    instance.session_id,
                    instance.root_pid,
                    instance.runtime_kind,
                    instance.command,
                    instance.cwd,
                    instance.started_at,
                    instance.status.as_str(),
                    metadata,
                ],
            )
            .map_err(|e| {
                error!(table = "runner_instances", err = %e, "record_start failed");
                e.to_string()
            })?;
            Ok(())
        })
    }

    /// Commit the set to check on retry before sending a signal. The caller
    /// must not signal if a concurrent update or a schema change rejected it.
    pub(crate) fn prepare_stop(
        &self,
        instance: &RunnerInstance,
        pids: &[u32],
    ) -> Result<bool, String> {
        let before = instance.metadata.as_ref().map(|m| m.to_string());
        let mut metadata = instance
            .metadata
            .clone()
            .unwrap_or_else(|| serde_json::json!({}));
        let map = metadata.as_object_mut().ok_or("invalid runner metadata")?;
        map.insert("pendingStopPids".to_string(), serde_json::json!(pids));
        self.db.write(|conn| {
            conn.execute(
                "UPDATE runner_instances SET metadata=?1
                 WHERE id=?2 AND root_pid=?3 AND status='running' AND metadata IS ?4",
                params![metadata.to_string(), instance.id, instance.root_pid, before],
            )
            .map(|n| n == 1)
            .map_err(|e| e.to_string())
        })
    }

    /// Only the outstanding request read by the caller may be settled. Never
    /// overwrite an exit code supplied by a concurrent PTY hook.
    pub(crate) fn finish_stop(&self, instance: &RunnerInstance, now: &str) -> Result<bool, String> {
        let before = instance.metadata.as_ref().map(|m| m.to_string());
        self.db.write_tx(TransactionBehavior::Immediate, |tx| {
            let n = tx
                .execute(
                    "UPDATE runner_instances SET exited_at=?1, status='exited'
                 WHERE id=?2 AND root_pid=?3 AND status='running' AND metadata IS ?4",
                    params![now, instance.id, instance.root_pid, before],
                )
                .map_err(|e| e.to_string())?;
            if n == 1 {
                tx.execute(
                    "DELETE FROM port_claims WHERE instance_id=?1",
                    [instance.id.as_str()],
                )
                .map_err(|e| e.to_string())?;
            }
            Ok(n == 1)
        })
    }

    pub fn mark_instance_exited(
        &self,
        id: &str,
        exited_at: &str,
        exit_code: Option<i32>,
        status: RunnerInstanceStatus,
    ) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute(
                "UPDATE runner_instances
                 SET exited_at = ?1, exit_code = ?2, status = ?3
                 WHERE id = ?4",
                params![exited_at, exit_code, status.as_str(), id],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub fn get_instance(&self, id: &str) -> Result<Option<RunnerInstance>, String> {
        self.db.read(|conn| {
            let result = conn.query_row(
                "SELECT id, profile_id, project_path, workspace_name, session_id, root_pid,
                        runtime_kind, command, cwd, started_at, exited_at, exit_code, status, metadata
                 FROM runner_instances WHERE id = ?1",
                params![id],
                Self::map_instance_row,
            );
            match result {
                Ok(inst) => Ok(Some(inst)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        })
    }

    pub fn list_active_instances(
        &self,
        project_path: Option<&str>,
    ) -> Result<Vec<RunnerInstance>, String> {
        self.db.read(|conn| {
            let (sql, want_filter) = if project_path.is_some() {
                (
                    "SELECT id, profile_id, project_path, workspace_name, session_id, root_pid,
                            runtime_kind, command, cwd, started_at, exited_at, exit_code, status, metadata
                     FROM runner_instances
                     WHERE status = 'running' AND project_path = ?1
                     ORDER BY started_at DESC",
                    true,
                )
            } else {
                (
                    "SELECT id, profile_id, project_path, workspace_name, session_id, root_pid,
                            runtime_kind, command, cwd, started_at, exited_at, exit_code, status, metadata
                     FROM runner_instances
                     WHERE status = 'running'
                     ORDER BY started_at DESC",
                    false,
                )
            };
            let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
            let rows = if want_filter {
                stmt.query_map(params![project_path.unwrap()], Self::map_instance_row)
            } else {
                stmt.query_map([], Self::map_instance_row)
            }
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();
            Ok(rows)
        })
    }

    /// 按 profile_id 列出仍在 running 的 instances（最新启动优先）
    pub fn list_active_by_profile(&self, profile_id: &str) -> Result<Vec<RunnerInstance>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, profile_id, project_path, workspace_name, session_id, root_pid,
                            runtime_kind, command, cwd, started_at, exited_at, exit_code, status, metadata
                     FROM runner_instances
                     WHERE status = 'running' AND profile_id = ?1
                     ORDER BY started_at DESC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![profile_id], Self::map_instance_row)
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            Ok(rows)
        })
    }

    pub fn find_active_instance_by_pid(&self, pid: u32) -> Result<Option<RunnerInstance>, String> {
        self.db.read(|conn| {
            let result = conn.query_row(
                "SELECT id, profile_id, project_path, workspace_name, session_id, root_pid,
                        runtime_kind, command, cwd, started_at, exited_at, exit_code, status, metadata
                 FROM runner_instances
                 WHERE status = 'running' AND root_pid = ?1
                 LIMIT 1",
                params![pid],
                Self::map_instance_row,
            );
            match result {
                Ok(inst) => Ok(Some(inst)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        })
    }

    // ============ PortClaim ============

    /// 用新一批 claims 替换某 instance 当前的端口快照（先删后插）
    pub fn replace_port_claims_for_instance(
        &self,
        instance_id: &str,
        claims: &[PortClaim],
    ) -> Result<(), String> {
        self.db.write_tx(TransactionBehavior::Deferred, |tx| {
            // Do not resurrect a snapshot after concurrent stop reconciliation.
            let running: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runner_instances WHERE id=?1 AND status='running')",
                [instance_id], |row| row.get(0)
            ).map_err(|e| e.to_string())?;
            if !running {
                return Ok(());
            }
            tx.execute(
                "DELETE FROM port_claims WHERE instance_id = ?1",
                params![instance_id],
            )
            .map_err(|e| e.to_string())?;
            for c in claims {
                tx.execute(
                    "INSERT OR IGNORE INTO port_claims
                        (instance_id, pid, port, protocol, listen_addr, detected_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        instance_id,
                        c.pid,
                        c.port,
                        c.protocol,
                        c.listen_addr,
                        c.detected_at,
                    ],
                )
                .map_err(|e| e.to_string())?;
            }
            Ok(())
        })
    }

    pub fn list_claims_by_port(&self, port: u16) -> Result<Vec<PortClaim>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, instance_id, pid, port, protocol, listen_addr, detected_at
                     FROM port_claims WHERE port = ?1 ORDER BY detected_at DESC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![port], Self::map_claim_row)
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            Ok(rows)
        })
    }

    pub fn list_claims_by_instance(&self, instance_id: &str) -> Result<Vec<PortClaim>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, instance_id, pid, port, protocol, listen_addr, detected_at
                     FROM port_claims WHERE instance_id = ?1 ORDER BY port ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![instance_id], Self::map_claim_row)
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            Ok(rows)
        })
    }

    // ============ Row mapping helpers ============

    fn map_profile_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunnerProfile> {
        let env_json: Option<String> = row.get(9)?;
        let ports_json: Option<String> = row.get(10)?;
        let env: HashMap<String, String> = env_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        let expected_ports: Vec<u16> = ports_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        Ok(RunnerProfile {
            id: row.get(0)?,
            project_path: row.get(1)?,
            workspace_name: row.get(2)?,
            name: row.get(3)?,
            command: row.get(4)?,
            cwd: row.get(5)?,
            runtime_kind: row.get(6)?,
            wsl_distro: row.get(7)?,
            ssh_machine_id: row.get(8)?,
            env,
            expected_ports,
            tool_hint: row.get(11)?,
            last_started_at: row.get(12)?,
            created_at: row.get(13)?,
            updated_at: row.get(14)?,
        })
    }

    fn map_instance_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunnerInstance> {
        let status_str: String = row.get(12)?;
        let metadata_str: Option<String> = row.get(13)?;
        let status =
            RunnerInstanceStatus::from_str(&status_str).unwrap_or(RunnerInstanceStatus::Running);
        let metadata = metadata_str
            .as_deref()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
        Ok(RunnerInstance {
            id: row.get(0)?,
            profile_id: row.get(1)?,
            project_path: row.get(2)?,
            workspace_name: row.get(3)?,
            session_id: row.get(4)?,
            root_pid: row.get::<_, i64>(5)? as u32,
            runtime_kind: row.get(6)?,
            command: row.get(7)?,
            cwd: row.get(8)?,
            started_at: row.get(9)?,
            exited_at: row.get(10)?,
            exit_code: row.get(11)?,
            status,
            metadata,
        })
    }

    fn map_claim_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PortClaim> {
        Ok(PortClaim {
            id: row.get(0)?,
            instance_id: row.get(1)?,
            pid: row.get::<_, i64>(2)? as u32,
            port: row.get::<_, i64>(3)? as u16,
            protocol: row.get(4)?,
            listen_addr: row.get(5)?,
            detected_at: row.get(6)?,
        })
    }
}

#[cfg(test)]
#[path = "runner_repo_tests.rs"]
mod tests;
