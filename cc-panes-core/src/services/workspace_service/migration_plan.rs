//! 迁移计划：校验来源与目标，并推导每个项目的目标位置。

use super::migration_paths;
use super::WorkspaceService;
use crate::models::{
    ProjectMigrationPlan, ProjectMigrationRequest, Workspace, WorkspaceMigrationItem,
    WorkspaceMigrationPlan, WorkspaceMigrationRequest, WorkspaceMigrationTargetKind,
    WorkspaceProject,
};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

impl WorkspaceService {
    pub(super) fn build_migration_plan(
        &self,
        request: &WorkspaceMigrationRequest,
    ) -> Result<(Workspace, WorkspaceMigrationPlan), String> {
        let workspace = self.get_workspace(&request.workspace_name)?;
        let source_root = workspace.path.clone().ok_or_else(|| {
            format!(
                "Workspace '{}' requires a local path before migration",
                workspace.name
            )
        })?;
        let source_root_path = PathBuf::from(&source_root);
        if !source_root_path.is_dir() {
            return Err(format!(
                "Workspace root does not exist or is not a directory: {}",
                source_root
            ));
        }

        let target_root = request.target_root.trim();
        if target_root.is_empty() {
            return Err("Migration target root cannot be empty".to_string());
        }

        if matches!(request.target_kind, WorkspaceMigrationTargetKind::Ssh) {
            return Err("SSH migration is not supported yet".to_string());
        }

        let resolved_target_root = match request.target_kind {
            WorkspaceMigrationTargetKind::Local => {
                PathBuf::from(target_root).to_string_lossy().to_string()
            }
            WorkspaceMigrationTargetKind::Wsl => Self::normalize_wsl_root(target_root)?,
            WorkspaceMigrationTargetKind::Ssh => unreachable!(),
        };

        let resolved_target_distro = self.resolve_target_distro(request)?;
        let physical_target_root = self.resolve_target_root_path(
            request.target_kind,
            &resolved_target_root,
            resolved_target_distro.as_deref(),
        )?;
        self.ensure_migration_target_available(
            &source_root_path,
            request.target_kind,
            &physical_target_root,
        )?;

        let (items, warnings) =
            Self::plan_migration_items(&workspace, &source_root, request, &resolved_target_root)?;

        let plan = WorkspaceMigrationPlan {
            workspace_name: workspace.name.clone(),
            source_root,
            root_destination: resolved_target_root.clone(),
            target_kind: request.target_kind,
            target_root: resolved_target_root,
            target_distro: resolved_target_distro,
            items,
            warnings,
        };

        Ok((workspace, plan))
    }

    /// 逐项目算出迁移后的位置：根目录内保持相对路径，根目录外放进 `externals/`。
    fn plan_migration_items(
        workspace: &Workspace,
        source_root: &str,
        request: &WorkspaceMigrationRequest,
        resolved_target_root: &str,
    ) -> Result<(Vec<WorkspaceMigrationItem>, Vec<String>), String> {
        let external_names = Self::build_external_name_map(&workspace.projects, source_root);
        let mut warnings = Vec::new();
        let mut items = Vec::new();

        for project in &workspace.projects {
            if project.ssh.is_some() {
                warnings.push(format!(
                    "Skipped SSH project '{}' during migration preview",
                    project.alias.as_deref().unwrap_or(&project.path)
                ));
                continue;
            }

            let source_path = PathBuf::from(&project.path);
            if !source_path.is_dir() {
                return Err(format!(
                    "Project path does not exist or is not a directory: {}",
                    project.path
                ));
            }

            let relative_path = Self::relative_path_from_workspace(&project.path, source_root);
            let (logical_relative_path, external) = match relative_path {
                Some(relative) => (relative, false),
                None => {
                    let folder_name =
                        external_names.get(&project.id).cloned().ok_or_else(|| {
                            format!("Failed to resolve external path for '{}'", project.path)
                        })?;
                    (format!("externals/{}", folder_name), true)
                }
            };

            let destination_path = Self::join_logical_path(
                request.target_kind,
                resolved_target_root,
                &logical_relative_path,
            );
            items.push(WorkspaceMigrationItem {
                project_id: project.id.clone(),
                project_name: Self::display_project_name(project),
                source_path: project.path.clone(),
                destination_path,
                relative_path: Some(logical_relative_path),
                external,
            });
        }

        Ok((items, warnings))
    }

    pub(super) fn build_project_migration_plan(
        &self,
        request: &ProjectMigrationRequest,
    ) -> Result<(Workspace, ProjectMigrationPlan), String> {
        let workspace = self.get_workspace(&request.workspace_name)?;
        let project = workspace
            .projects
            .iter()
            .find(|item| item.id == request.project_id)
            .ok_or_else(|| {
                format!(
                    "Project '{}' does not exist in workspace '{}'",
                    request.project_id, request.workspace_name
                )
            })?;

        if project.ssh.is_some() {
            return Err("SSH projects are not supported for migration".to_string());
        }

        let source_root_path = PathBuf::from(&project.path);
        if !source_root_path.is_dir() {
            return Err(format!(
                "Project path does not exist or is not a directory: {}",
                project.path
            ));
        }

        let target_root = request.target_root.trim();
        if target_root.is_empty() {
            return Err("Migration target root cannot be empty".to_string());
        }

        if matches!(request.target_kind, WorkspaceMigrationTargetKind::Ssh) {
            return Err("SSH migration is not supported yet".to_string());
        }

        let resolved_target_root = match request.target_kind {
            WorkspaceMigrationTargetKind::Local => {
                PathBuf::from(target_root).to_string_lossy().to_string()
            }
            WorkspaceMigrationTargetKind::Wsl => Self::normalize_wsl_root(target_root)?,
            WorkspaceMigrationTargetKind::Ssh => unreachable!(),
        };

        let resolved_target_distro = self.resolve_target_distro_for_kind(
            request.target_kind,
            request.target_distro.as_deref(),
        )?;
        let physical_target_root = self.resolve_target_root_path(
            request.target_kind,
            &resolved_target_root,
            resolved_target_distro.as_deref(),
        )?;
        self.ensure_migration_target_available(
            &source_root_path,
            request.target_kind,
            &physical_target_root,
        )?;

        let plan = ProjectMigrationPlan {
            workspace_name: workspace.name.clone(),
            project_id: project.id.clone(),
            project_name: Self::display_project_name(project),
            source_path: project.path.clone(),
            destination_path: resolved_target_root.clone(),
            target_kind: request.target_kind,
            target_root: resolved_target_root,
            target_distro: resolved_target_distro,
            warnings: Vec::new(),
        };

        Ok((workspace, plan))
    }

    fn resolve_target_distro(
        &self,
        request: &WorkspaceMigrationRequest,
    ) -> Result<Option<String>, String> {
        self.resolve_target_distro_for_kind(request.target_kind, request.target_distro.as_deref())
    }

    fn resolve_target_distro_for_kind(
        &self,
        target_kind: WorkspaceMigrationTargetKind,
        requested_distro: Option<&str>,
    ) -> Result<Option<String>, String> {
        #[cfg(not(target_os = "windows"))]
        let _ = requested_distro;

        match target_kind {
            WorkspaceMigrationTargetKind::Local => Ok(None),
            WorkspaceMigrationTargetKind::Wsl => {
                #[cfg(target_os = "windows")]
                {
                    let requested = requested_distro
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string);
                    if requested.is_some() {
                        return Ok(requested);
                    }
                    crate::services::wsl_discovery_service::resolve_default_distro()
                        .map_err(|error| {
                            format!("Failed to resolve WSL default distro: {}", error)
                        })?
                        .ok_or_else(|| "No default WSL distro found".to_string())
                        .map(Some)
                }

                #[cfg(not(target_os = "windows"))]
                {
                    Err("WSL migration is only supported on Windows".to_string())
                }
            }
            WorkspaceMigrationTargetKind::Ssh => Ok(None),
        }
    }

    pub(super) fn resolve_physical_target_root(
        &self,
        plan: &WorkspaceMigrationPlan,
    ) -> Result<PathBuf, String> {
        self.resolve_target_root_path(
            plan.target_kind,
            &plan.target_root,
            plan.target_distro.as_deref(),
        )
    }

    pub(super) fn resolve_target_root_path(
        &self,
        target_kind: WorkspaceMigrationTargetKind,
        target_root: &str,
        target_distro: Option<&str>,
    ) -> Result<PathBuf, String> {
        match target_kind {
            WorkspaceMigrationTargetKind::Local => Ok(PathBuf::from(target_root)),
            WorkspaceMigrationTargetKind::Wsl => {
                #[cfg(target_os = "windows")]
                {
                    let distro = target_distro
                        .filter(|value| !value.trim().is_empty())
                        .ok_or_else(|| "WSL migration requires a distro".to_string())?;
                    Ok(Self::wsl_remote_to_windows_path(distro, target_root))
                }

                #[cfg(not(target_os = "windows"))]
                {
                    let _ = target_distro;
                    Err("WSL migration is only supported on Windows".to_string())
                }
            }
            WorkspaceMigrationTargetKind::Ssh => {
                Err("SSH migration is not supported yet".to_string())
            }
        }
    }

    fn ensure_migration_target_available(
        &self,
        source_root: &Path,
        _target_kind: WorkspaceMigrationTargetKind,
        physical_target_root: &Path,
    ) -> Result<(), String> {
        migration_paths::ensure_separate_target(source_root, physical_target_root)?;

        if physical_target_root.exists() {
            let mut entries = fs::read_dir(physical_target_root)
                .map_err(|e| format!("Failed to inspect migration target: {}", e))?;
            if entries
                .next()
                .transpose()
                .map_err(|e| e.to_string())?
                .is_some()
            {
                return Err(format!(
                    "Migration target directory must be empty: {}",
                    physical_target_root.display()
                ));
            }
        }

        Ok(())
    }

    pub(super) fn resolve_item_target_path(
        &self,
        plan: &WorkspaceMigrationPlan,
        item: &WorkspaceMigrationItem,
    ) -> Result<PathBuf, String> {
        let relative_path = item
            .relative_path
            .as_deref()
            .ok_or_else(|| format!("Missing relative path for '{}'", item.project_name))?;
        Ok(Self::join_relative_path(
            &self.resolve_physical_target_root(plan)?,
            relative_path,
        ))
    }

    pub(super) fn build_external_name_map(
        projects: &[WorkspaceProject],
        workspace_root: &str,
    ) -> HashMap<String, String> {
        let mut name_counts: HashMap<String, usize> = HashMap::new();
        for project in projects.iter().filter(|project| {
            project.ssh.is_none()
                && Self::relative_path_from_workspace(&project.path, workspace_root).is_none()
        }) {
            let basename = Self::path_basename(&project.path);
            *name_counts.entry(basename).or_default() += 1;
        }

        let mut mapping = HashMap::new();
        for project in projects.iter().filter(|project| {
            project.ssh.is_none()
                && Self::relative_path_from_workspace(&project.path, workspace_root).is_none()
        }) {
            let basename = Self::path_basename(&project.path);
            let name = if name_counts.get(&basename).copied().unwrap_or(0) > 1 {
                let short_id = project.id.chars().take(8).collect::<String>();
                format!("{}--{}", basename, short_id)
            } else {
                basename
            };
            mapping.insert(project.id.clone(), name);
        }

        mapping
    }

    pub(super) fn relative_path_from_workspace(
        project_path: &str,
        workspace_root: &str,
    ) -> Option<String> {
        migration_paths::relative_project_path(project_path, workspace_root)
    }

    pub(super) fn normalize_wsl_root(path: &str) -> Result<String, String> {
        if !path.starts_with('/') {
            return Err("WSL migration target must be an absolute Linux path".to_string());
        }
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() {
            Ok("/".to_string())
        } else {
            Ok(trimmed.to_string())
        }
    }

    pub(super) fn join_logical_path(
        target_kind: WorkspaceMigrationTargetKind,
        root: &str,
        relative: &str,
    ) -> String {
        if relative.is_empty() {
            return root.to_string();
        }

        match target_kind {
            WorkspaceMigrationTargetKind::Local => {
                Self::join_relative_path(Path::new(root), relative)
                    .to_string_lossy()
                    .to_string()
            }
            WorkspaceMigrationTargetKind::Wsl | WorkspaceMigrationTargetKind::Ssh => {
                format!(
                    "{}/{}",
                    root.trim_end_matches('/'),
                    relative.trim_start_matches('/')
                )
            }
        }
    }

    pub(super) fn join_relative_path(root: &Path, relative: &str) -> PathBuf {
        relative
            .split('/')
            .filter(|segment| !segment.is_empty())
            .fold(root.to_path_buf(), |current, segment| current.join(segment))
    }

    pub(super) fn normalize_relative_path(path: &str) -> String {
        path.replace('\\', "/").trim_start_matches("./").to_string()
    }

    pub(super) fn normalize_compare_path(path: &str) -> String {
        migration_paths::comparison_key(path)
    }

    pub(super) fn path_basename(path: &str) -> String {
        Path::new(path)
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "project".to_string())
    }

    pub(super) fn display_project_name(project: &WorkspaceProject) -> String {
        project
            .alias
            .clone()
            .unwrap_or_else(|| Self::path_basename(&project.path))
    }

    #[cfg(target_os = "windows")]
    pub(super) fn wsl_remote_to_windows_path(distro: &str, remote_path: &str) -> PathBuf {
        PathBuf::from(cc_panes_paths::to_windows_unc(remote_path, distro))
    }
}
