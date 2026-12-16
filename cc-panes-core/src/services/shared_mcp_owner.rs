//! Shared server ownership is process scoped. A desktop can keep its existing
//! façade while a compatible daemon manages children and serializes mutations.
use super::SharedMcpService;
use crate::models::shared_mcp::{SharedMcpServerConfig, SharedMcpServerStatus};
use crate::utils::file_lock::FileLock;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs::OpenOptions, path::Path};

pub const CAPABILITY: &str = "shared_mcp_owner_v1";
pub const PATH: &str = "/api/shared-mcp/owner";

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Operation {
    Status,
    Start {
        name: String,
    },
    Stop {
        name: String,
    },
    Restart {
        name: String,
    },
    Remove {
        name: String,
    },
    Upsert {
        name: String,
        config: SharedMcpServerConfig,
    },
    Import {
        name: String,
        command: String,
        args: Vec<String>,
        env: HashMap<String, String>,
    },
    Settings {
        start: u16,
        end: u16,
        interval: u64,
        restarts: u32,
    },
}

/// The desktop reads configuration from disk. Only runtime metadata comes back.
#[derive(Serialize, Deserialize)]
pub struct Running {
    pub pid: Option<u32>,
    pub status: SharedMcpServerStatus,
    pub restarts: u32,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Reply {
    pub servers: HashMap<String, Running>,
    pub port: Option<u16>,
}

pub type Remote = Box<dyn Fn(Operation) -> Result<Reply, String> + Send + Sync>;

#[derive(Default)]
pub(super) struct Ownership {
    remote: parking_lot::RwLock<Option<std::sync::Arc<Remote>>>,
    pub serial: parking_lot::ReentrantMutex<()>,
    guard: parking_lot::Mutex<Option<FileLock>>,
}

impl Ownership {
    pub fn remote(&self) -> Option<std::sync::Arc<Remote>> {
        self.remote.read().clone()
    }
    pub fn is_local(&self) -> bool {
        self.guard.lock().is_some()
    }
    pub fn acquire_local(&self, config: &Path) -> Result<(), String> {
        let _serial = self.serial.lock();
        self.lock_file(config)?;
        self.remote.write().take();
        Ok(())
    }

    pub fn claim(&self, config: &Path) -> Result<(), String> {
        let _serial = self.serial.lock();
        if self.remote().is_some() {
            return Err("shared MCP is owned by the daemon".into());
        }
        self.lock_file(config)
    }
    fn lock_file(&self, config: &Path) -> Result<(), String> {
        if self.guard.lock().is_some() {
            return Ok(());
        }
        let path = config.with_extension("owner.lock");
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| e.to_string())?;
        let lock = FileLock::try_acquire(file)
            .map_err(|e| format!("Shared MCP is already managed by another process: {e}"))?;
        *self.guard.lock() = Some(lock);
        Ok(())
    }

    /// Only the owning service releases its handle, after closing admission
    /// and stopping its children. Dropping the guard unlocks explicitly, so a
    /// concurrent spawn cannot delay the successor. Never unlink a lock file another owner uses.
    pub(super) fn release(&self) {
        let _serial = self.serial.lock();
        drop(self.guard.lock().take());
    }

    pub fn follow(&self, remote: Remote) -> Result<(), String> {
        let _serial = self.serial.lock();
        if self.guard.lock().is_some() {
            return Err("cannot transfer live shared servers".into());
        }
        *self.remote.write() = Some(std::sync::Arc::new(remote));
        Ok(())
    }
}

impl Operation {
    pub fn execute(self, svc: &SharedMcpService) -> Result<Reply, String> {
        let mut reply = Reply::default();
        match self {
            Self::Status => {
                for entry in svc.get_all_status() {
                    reply.servers.insert(
                        entry.name,
                        Running {
                            pid: entry.pid,
                            status: entry.status,
                            restarts: entry.restart_count,
                        },
                    );
                }
            }
            Self::Start { name } => svc.start_server(&name)?,
            Self::Stop { name } => svc.try_stop_server(&name)?,
            Self::Restart { name } => svc.restart_server(&name)?,
            Self::Remove { name } => svc.remove_server(&name)?,
            Self::Upsert { name, config } => svc.upsert_server(&name, config)?,
            Self::Import {
                name,
                command,
                args,
                env,
            } => reply.port = Some(svc.add_imported_server(&name, command, args, env)?),
            Self::Settings {
                start,
                end,
                interval,
                restarts,
            } => svc.update_global_config(start, end, interval, restarts)?,
        }
        Ok(reply)
    }
}

#[cfg(test)]
#[path = "shared_mcp_owner_tests.rs"]
mod tests;
