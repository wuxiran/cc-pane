//! workspace.json 的读写与并发保护。

use super::persistence::{self, RegistryWriteGuard};
use super::WorkspaceService;
use crate::models::Workspace;
use std::fs;
use std::path::PathBuf;

impl WorkspaceService {
    pub(super) fn read_workspace_json(&self, path: &PathBuf) -> Result<Workspace, String> {
        let content =
            fs::read_to_string(path).map_err(|e| format!("Failed to read file: {}", e))?;

        let mut workspace: Workspace =
            serde_json::from_str(&content).map_err(|e| format!("Failed to parse JSON: {}", e))?;
        workspace.revision = Some(persistence::revision(content.as_bytes()));
        Ok(workspace)
    }

    /// Explicitly replace a workspace snapshot. Read/modify/write callers should use
    /// `update_workspace_with` so their read is part of the same transaction.
    pub fn write_workspace_json(&self, name: &str, workspace: &Workspace) -> Result<(), String> {
        self.save_workspace_snapshot(name, workspace).map(|_| ())
    }

    /// Reject a stale form snapshot instead of overwriting concurrent project edits.
    pub fn save_workspace_snapshot(
        &self,
        name: &str,
        workspace: &Workspace,
    ) -> Result<Workspace, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        if let Some(expected) = workspace.revision.as_ref() {
            let current = self.get_workspace(name)?;
            if current.revision.as_ref() != Some(expected) {
                return Err(
                    "WORKSPACE_CHANGED: Workspace changed; reload before saving".to_string()
                );
            }
        }
        self.write_workspace_json_locked(name, workspace)?;
        self.get_workspace(name)
    }

    pub fn update_workspace_with<T>(
        &self,
        name: &str,
        update: impl FnOnce(&mut Workspace) -> Result<T, String>,
    ) -> Result<T, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut workspace = self.get_workspace(name)?;
        let result = update(&mut workspace)?;
        self.write_workspace_json_locked(name, &workspace)?;
        Ok(result)
    }

    pub(super) fn write_workspace_json_locked(
        &self,
        name: &str,
        workspace: &Workspace,
    ) -> Result<(), String> {
        let json_path = self.workspace_json_path(name);
        if !self.workspace_dir(name).is_dir() {
            return Err(format!("Workspace '{name}' does not exist"));
        }
        let mut persisted = workspace.clone();
        persisted.revision = None;
        let content = serde_json::to_string_pretty(&persisted)
            .map_err(|e| format!("Failed to serialize JSON: {}", e))?;

        crate::utils::atomic_file::write_atomic(&json_path, content)
            .map_err(|e| format!("Failed to write file: {}", e))?;

        Ok(())
    }
}
