//! 迁移前快照的读写，供回滚使用。

use super::WorkspaceService;
use crate::models::{ProjectMigrationPlan, Workspace, WorkspaceMigrationPlan};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkspaceMigrationSnapshot {
    pub(super) workspace: Workspace,
    plan: WorkspaceMigrationPlan,
    created_at: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectMigrationSnapshot {
    pub(super) workspace: Workspace,
    plan: ProjectMigrationPlan,
    created_at: String,
}

impl WorkspaceService {
    pub(super) fn write_migration_snapshot(
        &self,
        workspace: &Workspace,
        plan: &WorkspaceMigrationPlan,
        snapshot_id: &str,
    ) -> Result<(), String> {
        let snapshot_dir = self.migration_snapshot_dir(&workspace.name);
        fs::create_dir_all(&snapshot_dir)
            .map_err(|e| format!("Failed to create migration snapshot directory: {}", e))?;

        let snapshot = WorkspaceMigrationSnapshot {
            workspace: workspace.clone(),
            plan: plan.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
        };
        let content = serde_json::to_string_pretty(&snapshot)
            .map_err(|e| format!("Failed to serialize migration snapshot: {}", e))?;
        fs::write(snapshot_dir.join(format!("{}.json", snapshot_id)), content)
            .map_err(|e| format!("Failed to write migration snapshot: {}", e))?;
        Ok(())
    }

    pub(super) fn read_migration_snapshot(
        &self,
        workspace_name: &str,
        snapshot_id: &str,
    ) -> Result<WorkspaceMigrationSnapshot, String> {
        let path = self
            .migration_snapshot_dir(workspace_name)
            .join(format!("{}.json", snapshot_id));
        let content = fs::read_to_string(&path)
            .map_err(|e| format!("Failed to read migration snapshot: {}", e))?;
        serde_json::from_str(&content)
            .map_err(|e| format!("Failed to parse migration snapshot: {}", e))
    }

    pub(super) fn write_project_migration_snapshot(
        &self,
        workspace: &Workspace,
        plan: &ProjectMigrationPlan,
        snapshot_id: &str,
    ) -> Result<(), String> {
        let snapshot_dir = self.project_migration_snapshot_dir(&workspace.name);
        fs::create_dir_all(&snapshot_dir).map_err(|e| {
            format!(
                "Failed to create project migration snapshot directory: {}",
                e
            )
        })?;

        let snapshot = ProjectMigrationSnapshot {
            workspace: workspace.clone(),
            plan: plan.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
        };
        let content = serde_json::to_string_pretty(&snapshot)
            .map_err(|e| format!("Failed to serialize project migration snapshot: {}", e))?;
        fs::write(snapshot_dir.join(format!("{}.json", snapshot_id)), content)
            .map_err(|e| format!("Failed to write project migration snapshot: {}", e))?;
        Ok(())
    }

    pub(super) fn read_project_migration_snapshot(
        &self,
        workspace_name: &str,
        snapshot_id: &str,
    ) -> Result<ProjectMigrationSnapshot, String> {
        let path = self
            .project_migration_snapshot_dir(workspace_name)
            .join(format!("{}.json", snapshot_id));
        let content = fs::read_to_string(&path)
            .map_err(|e| format!("Failed to read project migration snapshot: {}", e))?;
        serde_json::from_str(&content)
            .map_err(|e| format!("Failed to parse project migration snapshot: {}", e))
    }

    fn migration_snapshot_dir(&self, workspace_name: &str) -> PathBuf {
        self.base_dir
            .parent()
            .unwrap_or(&self.base_dir)
            .join("workspace-migrations")
            .join(workspace_name)
    }

    fn project_migration_snapshot_dir(&self, workspace_name: &str) -> PathBuf {
        self.base_dir
            .parent()
            .unwrap_or(&self.base_dir)
            .join("project-migrations")
            .join(workspace_name)
    }
}
