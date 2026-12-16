use crate::utils::{AppError, AppResult};
use cc_panes_core::models::{
    KillProcessResult, ResourcePolicyStatus, ResourceTree, SessionResourcePolicy, SystemStats,
};
use cc_panes_core::services::SystemStatsService;
use std::sync::Arc;
use tauri::State;

use crate::services::heavy_command_sampler::{
    clear_recovered_job_memory_warnings, job_memory_warnings_of, session_roots,
};
use crate::services::TerminalBackendState;

async fn get_system_stats_from(service: Arc<SystemStatsService>) -> AppResult<SystemStats> {
    let started = std::time::Instant::now();
    let stats = tauri::async_runtime::spawn_blocking(move || service.get_system_stats())
        .await
        .map_err(|error| AppError::from(error.to_string()))?;
    tracing::debug!(
        elapsed_micros = started.elapsed().as_micros(),
        "[system-stats] pull sample completed"
    );
    Ok(stats)
}

#[tauri::command]
pub async fn get_system_stats(
    service: State<'_, Arc<SystemStatsService>>,
) -> AppResult<SystemStats> {
    get_system_stats_from(service.inner().clone()).await
}

#[tauri::command]
pub async fn get_resource_tree(
    stats_service: State<'_, Arc<SystemStatsService>>,
    terminal_backend: State<'_, Arc<TerminalBackendState>>,
) -> AppResult<ResourceTree> {
    let backend = terminal_backend.backend();
    let statuses = backend.get_all_status()?;
    let warnings = job_memory_warnings_of(&statuses);
    let roots = session_roots(statuses);
    let service = stats_service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let tree = service.get_resource_tree(&roots);
        // W5：弹层刷新也是一次树采样，顺手清掉已回落的 Job 内存告警（不另起轮询）。
        if !warnings.is_empty() {
            clear_recovered_job_memory_warnings(backend.as_ref(), &warnings, &tree.sessions);
        }
        tree
    })
    .await
    .map_err(|error| AppError::from(error.to_string()))
}

#[tauri::command]
pub async fn kill_orphan_processes(
    pids: Vec<u32>,
    stats_service: State<'_, Arc<SystemStatsService>>,
    terminal_backend: State<'_, Arc<TerminalBackendState>>,
) -> AppResult<Vec<KillProcessResult>> {
    let roots = session_roots(terminal_backend.backend().get_all_status()?);
    let service = stats_service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || service.kill_orphan_processes(&pids, &roots))
        .await
        .map_err(|error| AppError::from(error.to_string()))
}

/// 资源管理器会话行三态（正常 / 让路 / 效率模式）。daemon 模式下打到 daemon；
/// 旧 daemon 缺路由回 `Unsupported("daemon too old")`，由 UI 显示而非报错。
#[tauri::command]
pub async fn set_session_resource_policy(
    session_id: String,
    policy: SessionResourcePolicy,
    terminal_backend: State<'_, Arc<TerminalBackendState>>,
) -> AppResult<ResourcePolicyStatus> {
    let backend = terminal_backend.backend();
    tauri::async_runtime::spawn_blocking(move || backend.set_resource_policy(&session_id, policy))
        .await
        .map_err(|error| AppError::from(error.to_string()))?
}

#[cfg(test)]
#[path = "system_stats_commands_tests.rs"]
mod tests;
