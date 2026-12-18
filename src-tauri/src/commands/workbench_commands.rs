//! 工作台命令（docs/118）。全部返回 `ccpanes.task-thread/1`（docs/119）。
//!
//! 列表会取终端实时状态（daemon 模式下是一次跨进程请求），一律放到阻塞线程里跑。
use cc_panes_core::models::workbench::{
    CreateWorkbenchLinkRequest, CreateWorkbenchTaskRequest, ListWorkbenchTasksQuery, TaskThread,
    UpdateWorkbenchTaskRequest, WorkbenchLinkKind, WorkbenchTaskLink,
};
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

#[tauri::command]
pub async fn workbench_list_tasks(
    service: State<'_, Arc<WorkbenchService>>,
    query: Option<ListWorkbenchTasksQuery>,
) -> AppResult<Vec<TaskThread>> {
    let query = query.unwrap_or_default();
    blocking(&service, move |svc| svc.list_threads(&query)).await
}

#[tauri::command]
pub async fn workbench_get_task(
    service: State<'_, Arc<WorkbenchService>>,
    id: String,
) -> AppResult<Option<TaskThread>> {
    blocking(&service, move |svc| svc.get_thread(&id)).await
}

#[tauri::command]
pub async fn workbench_create_task(
    service: State<'_, Arc<WorkbenchService>>,
    request: CreateWorkbenchTaskRequest,
) -> AppResult<TaskThread> {
    debug!(title = %request.title, "cmd::workbench_create_task");
    blocking(&service, move |svc| svc.create_task(request)).await
}

#[tauri::command]
pub async fn workbench_update_task(
    service: State<'_, Arc<WorkbenchService>>,
    id: String,
    request: UpdateWorkbenchTaskRequest,
) -> AppResult<TaskThread> {
    debug!(id = %id, "cmd::workbench_update_task");
    blocking(&service, move |svc| svc.update_task(&id, request)).await
}

#[tauri::command]
pub async fn workbench_delete_task(
    service: State<'_, Arc<WorkbenchService>>,
    id: String,
) -> AppResult<bool> {
    debug!(id = %id, "cmd::workbench_delete_task");
    blocking(&service, move |svc| svc.delete_task(&id)).await
}

/// 合并回去：`source` 并进 `target`。
#[tauri::command]
pub async fn workbench_merge_tasks(
    service: State<'_, Arc<WorkbenchService>>,
    source: String,
    target: String,
) -> AppResult<TaskThread> {
    debug!(source = %source, target = %target, "cmd::workbench_merge_tasks");
    blocking(&service, move |svc| svc.merge_tasks(&source, &target)).await
}

/// 把会话的当前段挂到某个任务（「移到任务…」）。
#[tauri::command]
pub async fn workbench_attach_session(
    service: State<'_, Arc<WorkbenchService>>,
    task_id: String,
    session_id: String,
) -> AppResult<TaskThread> {
    blocking(&service, move |svc| {
        svc.attach_session(&task_id, &session_id)
    })
    .await
}

/// 面板把话发给了任务的会话：立刻记进脉络（不等 CLI 的 hook 回报）。
#[tauri::command]
pub async fn workbench_note_sent_prompt(
    service: State<'_, Arc<WorkbenchService>>,
    task_id: String,
    session_id: Option<String>,
    text: String,
) -> AppResult<bool> {
    blocking(&service, move |svc| {
        svc.note_sent_prompt(&task_id, session_id.as_deref(), &text)
    })
    .await
}

/// 用户看到了这个会话（聚焦 / 带我去）：清「待验收」。
#[tauri::command]
pub async fn workbench_mark_seen(
    service: State<'_, Arc<WorkbenchService>>,
    session_id: String,
) -> AppResult<bool> {
    blocking(&service, move |svc| svc.mark_seen(&session_id)).await
}

/// 手动「刷新摘要」（不吃 60 秒防抖）。
#[tauri::command]
pub async fn workbench_refresh_digest(
    service: State<'_, Arc<WorkbenchService>>,
    id: String,
) -> AppResult<TaskThread> {
    blocking(&service, move |svc| svc.refresh_task_digest(&id)).await
}

/// 对账：把已经活着、工作台还不认识的 agent 会话归入任务。返回新接入的任务 id。
#[tauri::command]
pub async fn workbench_reconcile(
    service: State<'_, Arc<WorkbenchService>>,
) -> AppResult<Vec<String>> {
    blocking(&service, |svc| svc.reconcile_live()).await
}

/// 从卡上开了一个终端：登记 launch id，新会话第一次出现就归到这张卡。
#[tauri::command]
pub async fn workbench_expect_launch(
    service: State<'_, Arc<WorkbenchService>>,
    task_id: String,
    launch_id: String,
) -> AppResult<()> {
    blocking(&service, move |svc| svc.expect_launch(&task_id, &launch_id)).await
}

/// 从当前会话拆出新任务：这个会话之后的轮次归新任务，新任务接续原任务。
#[tauri::command]
pub async fn workbench_split_session(
    service: State<'_, Arc<WorkbenchService>>,
    task_id: String,
    session_id: String,
    title: String,
) -> AppResult<TaskThread> {
    blocking(&service, move |svc| {
        svc.split_session(&task_id, &session_id, &title)
    })
    .await
}

/// 全部连线：手动的流程 / 关联 + 由父子、接续推导的。
#[tauri::command]
pub async fn workbench_list_links(
    service: State<'_, Arc<WorkbenchService>>,
) -> AppResult<Vec<WorkbenchTaskLink>> {
    blocking(&service, |svc| svc.all_links()).await
}

/// 在画布上连一条线（流程 / 父子 / 关联；接续不能手动连）。
#[tauri::command]
pub async fn workbench_create_link(
    service: State<'_, Arc<WorkbenchService>>,
    request: CreateWorkbenchLinkRequest,
) -> AppResult<WorkbenchTaskLink> {
    debug!(from = %request.from, to = %request.to, kind = request.kind.as_str(), "cmd::workbench_create_link");
    blocking(&service, move |svc| svc.create_link(request, "user")).await
}

/// 删一条线（父子线 = 清掉子任务的父任务）。
#[tauri::command]
pub async fn workbench_delete_link(
    service: State<'_, Arc<WorkbenchService>>,
    id: String,
) -> AppResult<bool> {
    debug!(id = %id, "cmd::workbench_delete_link");
    blocking(&service, move |svc| svc.delete_link(&id)).await
}

/// 改线的种类。
#[tauri::command]
pub async fn workbench_update_link(
    service: State<'_, Arc<WorkbenchService>>,
    id: String,
    kind: WorkbenchLinkKind,
) -> AppResult<WorkbenchTaskLink> {
    debug!(id = %id, kind = kind.as_str(), "cmd::workbench_update_link");
    blocking(&service, move |svc| svc.update_link_kind(&id, kind)).await
}
