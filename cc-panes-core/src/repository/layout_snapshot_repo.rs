use crate::models::{LayoutSnapshot, SaveLayoutSnapshotRequest};
use crate::repository::Database;
use std::sync::Arc;

pub struct LayoutSnapshotRepository {
    db: Arc<Database>,
}

impl LayoutSnapshotRepository {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    pub fn save_snapshot(&self, snapshot: &SaveLayoutSnapshotRequest) -> Result<(), String> {
        self.db.write(|conn| {
            let payload = serde_json::to_string(&snapshot.payload)
                .map_err(|e| format!("Failed to serialize layout payload: {}", e))?;
            conn.execute(
                "INSERT INTO layout_snapshots (
                profile_id, workspace_id, workspace_name, payload_json, saved_at, source
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(profile_id) DO UPDATE SET
                workspace_id = excluded.workspace_id,
                workspace_name = excluded.workspace_name,
                payload_json = excluded.payload_json,
                saved_at = excluded.saved_at,
                source = excluded.source",
                rusqlite::params![
                    snapshot.profile_id,
                    snapshot.workspace_id,
                    snapshot.workspace_name,
                    payload,
                    snapshot.saved_at,
                    snapshot.source,
                ],
            )
            .map_err(|e| format!("Failed to save layout snapshot: {}", e))?;
            Ok(())
        })
    }

    pub fn load_snapshot(&self, profile_id: &str) -> Result<Option<LayoutSnapshot>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
            .prepare(
                "SELECT profile_id, workspace_id, workspace_name, payload_json, saved_at, source
                 FROM layout_snapshots
                 WHERE profile_id = ?1",
            )
            .map_err(|e| format!("Failed to prepare layout snapshot query: {}", e))?;

            let result = stmt.query_row([profile_id], |row| {
                let payload_json: String = row.get(3)?;
                let payload = serde_json::from_str(&payload_json).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        3,
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })?;
                Ok(LayoutSnapshot {
                    profile_id: row.get(0)?,
                    workspace_id: row.get(1)?,
                    workspace_name: row.get(2)?,
                    payload,
                    saved_at: row.get(4)?,
                    source: row.get(5)?,
                })
            });

            match result {
                Ok(snapshot) => Ok(Some(snapshot)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => Err(format!("Failed to load layout snapshot: {}", e)),
            }
        })
    }

    pub fn clear_snapshot(&self, profile_id: &str) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute(
                "DELETE FROM layout_snapshots WHERE profile_id = ?1",
                [profile_id],
            )
            .map_err(|e| format!("Failed to clear layout snapshot: {}", e))?;
            Ok(())
        })
    }
}

#[cfg(test)]
#[path = "layout_snapshot_repo_tests.rs"]
mod tests;
