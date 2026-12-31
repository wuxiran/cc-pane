//! 标签定时任务命令（docs/127）。规则预览复用 `workbench_preview_schedule`。
use cc_panes_core::models::tab_schedule::{SetTabScheduleRequest, TabScheduleRun, TabScheduleView};
use cc_panes_core::services::TabScheduleService;
use cc_panes_core::utils::{AppError, AppResult};
use std::sync::Arc;
use tauri::State;

type Service<'a> = State<'a, Arc<TabScheduleService>>;

async fn blocking<T: Send + 'static>(
    service: &Service<'_>,
    task: impl FnOnce(&TabScheduleService) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    let service = service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || task(&service))
        .await
        .map_err(|error| AppError::from(error.to_string()))?
}

#[tauri::command]
pub async fn tab_schedule_list(
    service: Service<'_>,
    tab_id: Option<String>,
) -> AppResult<Vec<TabScheduleView>> {
    blocking(&service, move |svc| svc.list(tab_id.as_deref(), None)).await
}

#[tauri::command]
pub async fn tab_schedule_create(
    service: Service<'_>,
    request: SetTabScheduleRequest,
) -> AppResult<TabScheduleView> {
    blocking(&service, move |svc| svc.create(request, "user")).await
}

#[tauri::command]
pub async fn tab_schedule_update(
    service: Service<'_>,
    id: String,
    request: SetTabScheduleRequest,
) -> AppResult<TabScheduleView> {
    blocking(&service, move |svc| svc.update(&id, request)).await
}

#[tauri::command]
pub async fn tab_schedule_set_enabled(
    service: Service<'_>,
    id: String,
    enabled: bool,
) -> AppResult<TabScheduleView> {
    blocking(&service, move |svc| svc.set_enabled(&id, enabled)).await
}

/// 登记立即运行，下一跳执行。
#[tauri::command]
pub async fn tab_schedule_run_now(service: Service<'_>, id: String) -> AppResult<TabScheduleView> {
    blocking(&service, move |svc| svc.run_now(&id)).await
}

#[tauri::command]
pub async fn tab_schedule_delete(service: Service<'_>, id: String) -> AppResult<()> {
    blocking(&service, move |svc| svc.delete(&id)).await
}

#[tauri::command]
pub async fn tab_schedule_runs(service: Service<'_>, id: String) -> AppResult<Vec<TabScheduleRun>> {
    blocking(&service, move |svc| svc.runs(&id)).await
}

/// 标签关掉了：它们的定时停下。
#[tauri::command]
pub async fn tab_schedule_tabs_closed(service: Service<'_>, tab_ids: Vec<String>) -> AppResult<()> {
    blocking(&service, move |svc| svc.tabs_closed(&tab_ids).map(|_| ())).await
}

/// 标签重新打开（id 可能变了）：恢复它的定时。返回恢复几条。
#[tauri::command]
pub async fn tab_schedule_tab_reopened(
    service: Service<'_>,
    old_tab_id: String,
    new_tab_id: String,
) -> AppResult<usize> {
    blocking(&service, move |svc| {
        svc.tab_reopened(&old_tab_id, &new_tab_id)
    })
    .await
}

/// 前端投递完一次触发：sent | busy | failed。
#[tauri::command]
pub async fn tab_schedule_report(
    service: Service<'_>,
    run_id: String,
    status: String,
    session_id: Option<String>,
    detail: Option<String>,
) -> AppResult<()> {
    blocking(&service, move |svc| {
        svc.report(&run_id, &status, session_id, detail)
    })
    .await
}
