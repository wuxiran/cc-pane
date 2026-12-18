//! 工作台卡片定时命令：增删改、暂停恢复、立即运行、执行回报、编辑器预览。
use cc_panes_core::models::workbench::TaskThread;
use cc_panes_core::models::workbench_schedule::{
    ScheduleOptions, ScheduleRule, SetWorkbenchScheduleRequest,
};
use cc_panes_core::services::workbench::schedules::{preview_schedule, SchedulePreview};
use cc_panes_core::services::WorkbenchService;
use cc_panes_core::utils::{AppError, AppResult};
use std::sync::Arc;
use tauri::State;
use tracing::debug;

async fn blocking<T: Send + 'static>(
    service: &State<'_, Arc<WorkbenchService>>,
    task: impl FnOnce(&WorkbenchService) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    let service = service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || task(&service))
        .await
        .map_err(|error| AppError::from(error.to_string()))?
}

/// 新建（`request.id` 为空）或修改一条定时。
#[tauri::command]
pub async fn workbench_set_schedule(
    service: State<'_, Arc<WorkbenchService>>,
    task_id: String,
    request: SetWorkbenchScheduleRequest,
) -> AppResult<TaskThread> {
    debug!(task = %task_id, "cmd::workbench_set_schedule");
    blocking(&service, move |svc| svc.set_schedule(&task_id, request)).await
}

#[tauri::command]
pub async fn workbench_delete_schedule(
    service: State<'_, Arc<WorkbenchService>>,
    task_id: String,
    schedule_id: String,
) -> AppResult<TaskThread> {
    blocking(&service, move |svc| {
        svc.delete_schedule(&task_id, &schedule_id)
    })
    .await
}

/// 暂停 / 恢复。
#[tauri::command]
pub async fn workbench_set_schedule_enabled(
    service: State<'_, Arc<WorkbenchService>>,
    task_id: String,
    schedule_id: String,
    enabled: bool,
) -> AppResult<TaskThread> {
    blocking(&service, move |svc| {
        svc.set_schedule_enabled(&task_id, &schedule_id, enabled)
    })
    .await
}

/// 立即运行一次（不影响下一次到期）。
#[tauri::command]
pub async fn workbench_run_schedule_now(
    service: State<'_, Arc<WorkbenchService>>,
    task_id: String,
    schedule_id: String,
) -> AppResult<TaskThread> {
    blocking(&service, move |svc| {
        svc.run_schedule_now(&task_id, &schedule_id)
    })
    .await
}

/// 前端执行完一次触发：sent | launched | failed | missed。
#[tauri::command]
pub async fn workbench_report_schedule_run(
    service: State<'_, Arc<WorkbenchService>>,
    run_id: String,
    status: String,
    session_id: Option<String>,
    detail: Option<String>,
) -> AppResult<()> {
    blocking(&service, move |svc| {
        svc.report_schedule_run(&run_id, &status, session_id, detail)
    })
    .await
}

/// 编辑器实时校验：摘要 + 接下来几次。
#[tauri::command]
pub async fn workbench_preview_schedule(
    rule: ScheduleRule,
    options: Option<ScheduleOptions>,
    count: Option<usize>,
) -> AppResult<SchedulePreview> {
    preview_schedule(&rule, &options.unwrap_or_default(), count.unwrap_or(3))
}
