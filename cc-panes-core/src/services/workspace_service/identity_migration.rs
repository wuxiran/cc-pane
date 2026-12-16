//! 按项目身份去重、修复跨宿主路径的一次性数据迁移。

use super::persistence::RegistryWriteGuard;
use super::WorkspaceService;
use crate::models::{Workspace, WorkspaceProject};
use crate::utils::{project_identity_key, repair_persisted_project_path};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WorkspaceProjectIdentityMigrationReport {
    pub workspaces_updated: usize,
    pub projects_updated: usize,
    pub duplicates_removed: usize,
    pub backups_created: usize,
    pub projects_manifest_regenerated: usize,
}

impl WorkspaceService {
    /// Deduplicate every persisted workspace project list and repair unusable cross-host paths.
    ///
    /// Each changed `workspace.json` is backed up once as `workspace.json.bak` before writing.
    /// The project manifest is regenerated when the configured workspace root is accessible on this host.
    pub fn migrate_project_identities(
        &self,
    ) -> Result<WorkspaceProjectIdentityMigrationReport, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut report = WorkspaceProjectIdentityMigrationReport::default();
        if !self.base_dir.exists() {
            return Ok(report);
        }

        let mut workspace_files = fs::read_dir(&self.base_dir)
            .map_err(|e| format!("Failed to read workspaces directory: {e}"))?
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("workspace.json"))
            .filter(|path| path.is_file())
            .collect::<Vec<_>>();
        workspace_files.sort();

        for json_path in workspace_files {
            self.migrate_workspace_file(&json_path, &mut report)?;
        }

        Ok(report)
    }

    /// 处理单个 `workspace.json`：先备份，再重写项目清单，最后落盘。
    fn migrate_workspace_file(
        &self,
        json_path: &Path,
        report: &mut WorkspaceProjectIdentityMigrationReport,
    ) -> Result<(), String> {
        let original = fs::read(json_path).map_err(|e| {
            format!(
                "Failed to read workspace identity migration source '{}': {e}",
                json_path.display()
            )
        })?;
        let mut workspace: Workspace = serde_json::from_slice(&original).map_err(|e| {
            format!(
                "Failed to parse workspace identity migration source '{}': {e}",
                json_path.display()
            )
        })?;
        let (projects_updated, duplicates_removed) =
            deduplicate_workspace_projects(&mut workspace.projects);
        if projects_updated == 0 && duplicates_removed == 0 {
            return Ok(());
        }

        let backup_path = json_path.with_extension("json.bak");
        if !backup_path.exists() {
            fs::write(&backup_path, &original).map_err(|e| {
                format!(
                    "Failed to back up workspace identity migration source '{}': {e}",
                    json_path.display()
                )
            })?;
            report.backups_created += 1;
        }

        if let Some(root) = workspace
            .path
            .as_deref()
            .map(Path::new)
            .filter(|p| p.is_dir())
        {
            self.write_projects_manifest_for_root(root, &workspace)?;
            report.projects_manifest_regenerated += 1;
        }

        let content = serde_json::to_string_pretty(&workspace)
            .map_err(|e| format!("Failed to serialize migrated workspace: {e}"))?;
        crate::utils::atomic_file::write_atomic(json_path, content).map_err(|e| {
            format!(
                "Failed to write migrated workspace '{}': {e}",
                json_path.display()
            )
        })?;
        report.workspaces_updated += 1;
        report.projects_updated += projects_updated;
        report.duplicates_removed += duplicates_removed;
        Ok(())
    }
}

fn deduplicate_workspace_projects(projects: &mut Vec<WorkspaceProject>) -> (usize, usize) {
    let original = std::mem::take(projects);
    let mut canonical = Vec::<WorkspaceProject>::with_capacity(original.len());
    let mut winner_by_identity = HashMap::<String, usize>::new();
    let mut projects_updated = 0;
    let mut duplicates_removed = 0;

    for mut project in original {
        let persisted_path = repair_persisted_project_path(&project.path);
        let path_changed = project.path != persisted_path;
        project.path = persisted_path;
        let identity = project_identity_key(&project.path);

        if let Some(index) = winner_by_identity.get(&identity).copied() {
            if merge_workspace_project(&mut canonical[index], project) {
                projects_updated += 1;
            }
            duplicates_removed += 1;
            continue;
        }

        if path_changed {
            projects_updated += 1;
        }
        winner_by_identity.insert(identity, canonical.len());
        canonical.push(project);
    }

    *projects = canonical;
    (projects_updated, duplicates_removed)
}

fn merge_workspace_project(winner: &mut WorkspaceProject, candidate: WorkspaceProject) -> bool {
    let mut changed = false;
    changed |= fill_non_empty_string(&mut winner.alias, candidate.alias);
    changed |= fill_non_empty_string(&mut winner.launch_profile_id, candidate.launch_profile_id);
    changed |= fill_non_empty_string(&mut winner.wsl_remote_path, candidate.wsl_remote_path);
    if winner.ssh.is_none() && candidate.ssh.is_some() {
        winner.ssh = candidate.ssh;
        changed = true;
    }
    changed
}

fn fill_non_empty_string(target: &mut Option<String>, candidate: Option<String>) -> bool {
    let target_has_value = target
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let candidate_has_value = candidate
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    if !target_has_value && candidate_has_value {
        *target = candidate;
        true
    } else {
        false
    }
}
