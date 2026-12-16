//! 工作空间 / 项目迁移：预览、执行与回滚。

use super::persistence::RegistryWriteGuard;
use super::WorkspaceService;
use crate::models::{
    ProjectMigrationPlan, ProjectMigrationRequest, ProjectMigrationResult,
    ProjectMigrationRollbackResult, Workspace, WorkspaceMigrationItem, WorkspaceMigrationPlan,
    WorkspaceMigrationRequest, WorkspaceMigrationResult, WorkspaceMigrationRollbackResult,
    WorkspaceMigrationStatus, WorkspaceMigrationTargetKind, WorkspaceWslConfig,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

impl WorkspaceService {
    /// 预览工作空间迁移计划
    pub fn preview_workspace_migration(
        &self,
        request: &WorkspaceMigrationRequest,
    ) -> Result<WorkspaceMigrationPlan, String> {
        self.build_migration_plan(request).map(|(_, plan)| plan)
    }

    /// 执行工作空间迁移
    pub fn execute_workspace_migration(
        &self,
        request: &WorkspaceMigrationRequest,
    ) -> Result<WorkspaceMigrationResult, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let (workspace, plan) = self.build_migration_plan(request)?;
        let source_root = PathBuf::from(&plan.source_root);
        let target_root = self.resolve_physical_target_root(&plan)?;
        let snapshot_id = uuid::Uuid::new_v4().to_string();
        self.write_migration_snapshot(&workspace, &plan, &snapshot_id)?;

        self.ensure_directory_exists(&target_root)?;
        let mut stats = self.copy_workspace_shell(&workspace, &source_root, &target_root)?;

        for item in &plan.items {
            let destination = self.resolve_item_target_path(&plan, item)?;
            self.ensure_directory_exists(&destination)?;
            let item_stats =
                self.copy_directory_recursive(Path::new(&item.source_path), &destination)?;
            stats.files += item_stats.files;
            stats.bytes += item_stats.bytes;
        }

        let target_workspace = self.build_target_workspace_view(&workspace, &plan);
        self.ensure_workspace_files_at_path(&target_workspace, &target_root)?;
        self.verify_workspace_metadata(&source_root, &target_root)?;
        for item in &plan.items {
            self.verify_directory_copy(
                Path::new(&item.source_path),
                &self.resolve_item_target_path(&plan, item)?,
            )?;
        }

        let updated_workspace = self.build_workspace_after_migration(&workspace, &plan);
        let result_warnings = plan.warnings.clone();

        self.write_workspace_json_locked(&workspace.name, &updated_workspace)?;
        self.sync_projects_manifest(&updated_workspace);
        let updated_workspace = self.get_workspace(&workspace.name)?;

        Ok(WorkspaceMigrationResult {
            status: WorkspaceMigrationStatus::Succeeded,
            snapshot_id,
            workspace: updated_workspace,
            plan,
            copied_files: stats.files,
            copied_bytes: stats.bytes,
            warnings: result_warnings,
        })
    }

    /// 回滚工作空间迁移，仅恢复 workspace.json 与工作空间元数据文件
    pub fn rollback_workspace_migration(
        &self,
        workspace_name: &str,
        snapshot_id: &str,
    ) -> Result<WorkspaceMigrationRollbackResult, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let snapshot = self.read_migration_snapshot(workspace_name, snapshot_id)?;
        self.write_workspace_json_locked(workspace_name, &snapshot.workspace)?;
        self.sync_projects_manifest(&snapshot.workspace);
        Ok(WorkspaceMigrationRollbackResult {
            snapshot_id: snapshot_id.to_string(),
            workspace: self.get_workspace(workspace_name)?,
        })
    }

    pub fn preview_project_migration(
        &self,
        request: &ProjectMigrationRequest,
    ) -> Result<ProjectMigrationPlan, String> {
        self.build_project_migration_plan(request)
            .map(|(_, plan)| plan)
    }

    pub fn execute_project_migration(
        &self,
        request: &ProjectMigrationRequest,
    ) -> Result<ProjectMigrationResult, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let (workspace, plan) = self.build_project_migration_plan(request)?;
        let source_root = PathBuf::from(&plan.source_path);
        let target_root = self.resolve_target_root_path(
            plan.target_kind,
            &plan.target_root,
            plan.target_distro.as_deref(),
        )?;
        let snapshot_id = uuid::Uuid::new_v4().to_string();
        self.write_project_migration_snapshot(&workspace, &plan, &snapshot_id)?;

        self.ensure_directory_exists(&target_root)?;
        let stats = self.copy_directory_recursive(&source_root, &target_root)?;
        self.verify_directory_copy(&source_root, &target_root)?;

        let updated_workspace =
            self.build_workspace_after_project_migration(&workspace, &plan, &target_root);
        self.write_workspace_json_locked(&workspace.name, &updated_workspace)?;
        self.sync_projects_manifest(&updated_workspace);
        let updated_workspace = self.get_workspace(&workspace.name)?;

        Ok(ProjectMigrationResult {
            status: WorkspaceMigrationStatus::Succeeded,
            snapshot_id,
            workspace: updated_workspace,
            plan: plan.clone(),
            copied_files: stats.files,
            copied_bytes: stats.bytes,
            warnings: plan.warnings.clone(),
        })
    }

    pub fn rollback_project_migration(
        &self,
        workspace_name: &str,
        snapshot_id: &str,
    ) -> Result<ProjectMigrationRollbackResult, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let snapshot = self.read_project_migration_snapshot(workspace_name, snapshot_id)?;
        self.write_workspace_json_locked(workspace_name, &snapshot.workspace)?;
        self.sync_projects_manifest(&snapshot.workspace);
        Ok(ProjectMigrationRollbackResult {
            snapshot_id: snapshot_id.to_string(),
            workspace: self.get_workspace(workspace_name)?,
        })
    }

    fn build_workspace_after_migration(
        &self,
        workspace: &Workspace,
        plan: &WorkspaceMigrationPlan,
    ) -> Workspace {
        let item_map: HashMap<&str, &WorkspaceMigrationItem> = plan
            .items
            .iter()
            .map(|item| (item.project_id.as_str(), item))
            .collect();
        let mut next_workspace = workspace.clone();

        match plan.target_kind {
            WorkspaceMigrationTargetKind::Local => {
                next_workspace.path = Some(plan.target_root.clone());
                next_workspace.default_environment =
                    crate::models::WorkspaceLaunchEnvironment::Local;
                next_workspace.wsl = next_workspace.wsl.take().map(|mut config| {
                    config.remote_path = None;
                    config
                });
                for project in &mut next_workspace.projects {
                    if let Some(item) = item_map.get(project.id.as_str()) {
                        project.path = item.destination_path.clone();
                    }
                    project.wsl_remote_path = None;
                }
            }
            WorkspaceMigrationTargetKind::Wsl => {
                next_workspace.default_environment = crate::models::WorkspaceLaunchEnvironment::Wsl;
                next_workspace.wsl = Some(WorkspaceWslConfig {
                    distro: plan.target_distro.clone(),
                    remote_path: Some(plan.target_root.clone()),
                });
                for project in &mut next_workspace.projects {
                    if let Some(item) = item_map.get(project.id.as_str()) {
                        project.wsl_remote_path = Some(item.destination_path.clone());
                    }
                }
            }
            WorkspaceMigrationTargetKind::Ssh => {}
        }

        next_workspace
    }

    fn build_workspace_after_project_migration(
        &self,
        workspace: &Workspace,
        plan: &ProjectMigrationPlan,
        physical_target_root: &Path,
    ) -> Workspace {
        let mut next_workspace = workspace.clone();

        if let Some(project) = next_workspace
            .projects
            .iter_mut()
            .find(|item| item.id == plan.project_id)
        {
            match plan.target_kind {
                WorkspaceMigrationTargetKind::Local => {
                    project.path = plan.destination_path.clone();
                    project.wsl_remote_path = None;
                }
                WorkspaceMigrationTargetKind::Wsl => {
                    project.path = physical_target_root.to_string_lossy().to_string();
                    project.wsl_remote_path = Some(plan.destination_path.clone());
                }
                WorkspaceMigrationTargetKind::Ssh => {}
            }
        }

        next_workspace
    }

    fn build_target_workspace_view(
        &self,
        workspace: &Workspace,
        plan: &WorkspaceMigrationPlan,
    ) -> Workspace {
        let item_map: HashMap<&str, &WorkspaceMigrationItem> = plan
            .items
            .iter()
            .map(|item| (item.project_id.as_str(), item))
            .collect();
        let mut target_workspace = workspace.clone();
        target_workspace.path = Some(plan.target_root.clone());

        for project in &mut target_workspace.projects {
            if let Some(item) = item_map.get(project.id.as_str()) {
                project.path = item.destination_path.clone();
            }
        }

        target_workspace
    }
}
