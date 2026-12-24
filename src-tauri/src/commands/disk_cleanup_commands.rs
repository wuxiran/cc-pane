//! 磁盘清理命令。只在桌面端提供：会永久删除本机文件。
use crate::services::{DiskCleanupService, ProjectService, WorkspaceService};
use crate::utils::{AppError, AppResult};
use cc_panes_core::models::disk_cleanup::{
    DiskArtifactUsage, DiskCleanOutcome, DiskCleanupReport, DiskScanRoot, DiskVolume,
};
use std::collections::HashMap;
use std::sync::Arc;
use tauri::State;
use tokio::sync::Semaphore;

/// 测量大目录可能要一分钟以上，不占用文件命令共用的名额。
static MEASURE_JOBS: Semaphore = Semaphore::const_new(4);

async fn blocking<T: Send + 'static>(task: impl FnOnce() -> T + Send + 'static) -> AppResult<T> {
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|error| AppError::from(error.to_string()))
}

#[tauri::command]
pub async fn scan_disk_artifacts(
    extra_folders: Vec<String>,
    projects: State<'_, Arc<ProjectService>>,
    service: State<'_, Arc<DiskCleanupService>>,
    workspaces: State<'_, Arc<WorkspaceService>>,
) -> AppResult<DiskCleanupReport> {
    let service = service.inner().clone();
    let workspaces = workspaces.inner().clone();
    let projects = projects.inner().clone();
    blocking(move || {
        let mut names = HashMap::new();
        let mut roots = Vec::new();
        for project in workspaces
            .list_workspaces()?
            .into_iter()
            .flat_map(|workspace| workspace.projects)
            .filter(|project| project.ssh.is_none())
        {
            if let Some(alias) = project.alias {
                names.insert(project.path.clone(), alias);
            }
            roots.push(DiskScanRoot {
                path: project.path,
                registered: true,
            });
        }
        roots.extend(extra_folders.into_iter().map(|path| DiskScanRoot {
            path,
            registered: false,
        }));
        let protected = registered_projects(&projects)?;
        Ok(service.scan_protected(&roots, &names, &protected))
    })
    .await?
}

#[tauri::command]
pub async fn measure_disk_artifact(
    path: String,
    service: State<'_, Arc<DiskCleanupService>>,
) -> AppResult<DiskArtifactUsage> {
    let _permit = MEASURE_JOBS
        .acquire()
        .await
        .map_err(|error| AppError::from(error.to_string()))?;
    let service = service.inner().clone();
    blocking(move || service.measure(&path))
        .await?
        .map_err(AppError::from)
}

/// 每组目录一起清理能腾出多少空间。
#[tauri::command]
pub async fn estimate_disk_cleanup(
    groups: Vec<Vec<String>>,
    service: State<'_, Arc<DiskCleanupService>>,
) -> AppResult<Vec<u64>> {
    let service = service.inner().clone();
    blocking(move || service.estimate(&groups)).await
}

#[tauri::command]
pub async fn clean_disk_artifact(
    path: String,
    service: State<'_, Arc<DiskCleanupService>>,
    projects: State<'_, Arc<ProjectService>>,
    workspaces: State<'_, Arc<WorkspaceService>>,
) -> AppResult<DiskCleanOutcome> {
    let service = service.inner().clone();
    let projects = projects.inner().clone();
    let workspaces = workspaces.inner().clone();
    blocking(move || {
        let mut protected = registered_projects(&projects)?;
        protected.extend(
            workspaces
                .list_workspaces()?
                .into_iter()
                .flat_map(|workspace| workspace.projects)
                .filter(|project| project.ssh.is_none())
                .map(|project| project.path),
        );
        let outcome = service.clean_protected(&path, &protected);
        tracing::info!(path = %path, outcome = ?outcome, "cmd::clean_disk_artifact");
        Ok(outcome)
    })
    .await?
}

fn registered_projects(projects: &ProjectService) -> AppResult<Vec<String>> {
    Ok(projects
        .list_projects()?
        .into_iter()
        .map(|project| project.path)
        .collect())
}

#[tauri::command]
pub async fn get_disk_volumes(
    service: State<'_, Arc<DiskCleanupService>>,
) -> AppResult<Vec<DiskVolume>> {
    let service = service.inner().clone();
    blocking(move || service.volumes()).await
}

/// 家目录和已登记本机项目所在的磁盘，供「磁盘快满」提醒使用。
#[tauri::command]
pub async fn get_project_disk_volumes(
    service: State<'_, Arc<DiskCleanupService>>,
    workspaces: State<'_, Arc<WorkspaceService>>,
) -> AppResult<Vec<DiskVolume>> {
    let service = service.inner().clone();
    let workspaces = workspaces.inner().clone();
    blocking(move || {
        let paths = workspaces
            .list_workspaces()?
            .into_iter()
            .flat_map(|workspace| workspace.projects)
            .filter(|project| project.ssh.is_none())
            .map(|project| project.path)
            .collect::<Vec<_>>();
        Ok(service.volumes_of(&paths))
    })
    .await?
}
