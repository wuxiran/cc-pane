//! Only a host can write the bindings and workflow tables in auto mode.
//! Take the SQLite write lock *before* checking the term. A takeover therefore
//! serializes with the whole mutation, including read-modify-write operations.
use super::{Database, DbWrite, FromDbAccess};
use crate::models::orchestration_lease::{lease_fence_clause, LeaseFence};
use crate::utils::{AppError, AppResult};
use rusqlite::TransactionBehavior;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// Default desktop and standalone web keep the original local repository APIs.
/// A managed desktop starts without a term, a companion never gets one and the
/// daemon constructs fresh repositories for each term.
#[derive(Default, Clone)]
pub struct OrchestrationWriter(Option<Arc<Managed>>);

struct Managed {
    data_dir: PathBuf,
    fence: OnceLock<LeaseFence>,
}

impl OrchestrationWriter {
    pub fn managed(data_dir: &Path) -> Self {
        Self(Some(Arc::new(Managed {
            data_dir: data_dir.to_owned(),
            fence: OnceLock::new(),
        })))
    }

    pub fn install(&self, fence: LeaseFence) -> AppResult<()> {
        let managed = self.0.as_ref().ok_or_else(handover)?;
        if managed.fence.get_or_init(|| fence.clone()) != &fence {
            return Err(handover());
        }
        Ok(())
    }

    pub fn has_local_writer(&self) -> bool {
        self.0
            .as_ref()
            .is_none_or(|state| state.fence.get().is_some())
    }

    pub(crate) fn proxy_dir(&self) -> Option<&Path> {
        self.0.as_ref().map(|state| state.data_dir.as_path())
    }

    pub(super) fn write<T, E: FromDbAccess>(
        &self,
        db: &Database,
        work: impl FnOnce(&DbWrite<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        if self.0.is_none() {
            return db.write(work);
        }
        self.write_tx(db, TransactionBehavior::Immediate, work)
    }

    pub(super) fn write_tx<T, E: FromDbAccess>(
        &self,
        db: &Database,
        behavior: TransactionBehavior,
        work: impl FnOnce(&DbWrite<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        let Some(managed) = &self.0 else {
            return db.write_tx(behavior, work);
        };
        let fence = managed
            .fence
            .get()
            .ok_or_else(|| E::from_db_access(handover()))?;
        db.write_tx(TransactionBehavior::Immediate, |tx| {
            let owns: bool = tx
                .query_row(
                    &format!("SELECT {}", lease_fence_clause(1, 2)),
                    rusqlite::params![fence.epoch, fence.owner_id],
                    |row| row.get(0),
                )
                .map_err(|e| E::from_db_access(e.into()))?;
            if !owns {
                return Err(E::from_db_access(handover()));
            }
            work(tx)
        })
    }
}

fn handover() -> AppError {
    AppError::coded(
        "ORCHESTRATOR_HANDOVER",
        "the orchestration host is not the current writer",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::{TaskBindingRepository, WorkflowRepository};
    use crate::services::TaskBindingService;
    use serde_json::json;

    #[test]
    fn both_repositories_refuse_non_hosts_and_stale_terms_even_without_s4_enforcement() {
        let db = Arc::new(Database::new_in_memory().unwrap());
        let writer = OrchestrationWriter::managed(Path::new("unused"));
        let bindings = TaskBindingService::new(Arc::new(TaskBindingRepository::with_writer(
            db.clone(),
            writer.clone(),
        )));
        let workflow = WorkflowRepository::with_writer(db.clone(), writer.clone());
        let create = || {
            bindings.create(
                serde_json::from_value(json!({
                    "title": "one", "projectPath": "/tmp/project", "sessionId": "term-a"
                }))
                .unwrap(),
            )
        };
        assert!(!writer.has_local_writer());
        assert!(create().is_err());
        assert!(workflow.approve("wf", 0, "now", "desktop").is_err());
        let set_term = |epoch: i64, owner: &str| {
            db.connection()
                .unwrap()
                .execute(
                    "UPDATE orchestration_leases SET epoch=?1, owner_id=?2",
                    rusqlite::params![epoch, owner],
                )
                .unwrap();
        };
        set_term(7, "a");
        writer
            .install(LeaseFence {
                epoch: 7,
                owner_id: "a".to_string(),
            })
            .unwrap();
        let id = create().unwrap().id;
        assert!(writer.has_local_writer());
        assert_eq!(workflow.approve("wf", 0, "now", "desktop"), Ok(false));

        for (epoch, owner) in [(7, "other"), (8, "a")] {
            set_term(epoch, owner);
            assert!(bindings.delete(&id).is_err());
            assert!(bindings.record_terminal_exit("term-a", 1).is_err());
            assert!(bindings.get(&id).unwrap().unwrap().exit_code.is_none());
            assert!(workflow.approve("wf", 0, "now", "desktop").is_err());
            assert!(workflow.claim_task("wf", 0, "task").is_err());
            assert!(writer
                .install(LeaseFence {
                    epoch,
                    owner_id: owner.into()
                })
                .is_err());
        }
    }
}
