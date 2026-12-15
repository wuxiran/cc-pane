use crate::models::task_binding::*;
use crate::services::{TaskBindingService, TerminalService};
use crate::utils::AppResult;
use cc_panes_core::services::orchestration_write::OrchestrationWrite as Write;
use std::sync::Arc;
use tauri::State;
use tracing::debug;

#[tauri::command]
pub async fn create_task_binding(
    service: State<'_, Arc<TaskBindingService>>,
    request: CreateTaskBindingRequest,
) -> AppResult<TaskBinding> {
    debug!("cmd::create_task_binding");
    service.submit_write(Write::Create(request)).await
}

#[tauri::command]
pub fn get_task_binding(
    service: State<'_, Arc<TaskBindingService>>,
    id: String,
) -> AppResult<Option<TaskBinding>> {
    service.get(&id)
}

#[tauri::command]
pub fn find_task_binding_by_session(
    service: State<'_, Arc<TaskBindingService>>,
    session_id: String,
) -> AppResult<Option<TaskBinding>> {
    service.find_by_session_id(&session_id)
}

#[tauri::command]
pub async fn update_task_binding(
    service: State<'_, Arc<TaskBindingService>>,
    id: String,
    request: UpdateTaskBindingRequest,
) -> AppResult<TaskBinding> {
    debug!(id = %id, "cmd::update_task_binding");
    service.submit_write(Write::Update(id, request)).await
}

#[tauri::command]
pub async fn update_task_binding_patch(
    service: State<'_, Arc<TaskBindingService>>,
    id: String,
    patch: serde_json::Value,
) -> AppResult<TaskBinding> {
    debug!(id = %id, "cmd::update_task_binding_patch");
    service.submit_write(Write::Patch(id, patch)).await
}

#[tauri::command]
pub async fn delete_task_binding(
    service: State<'_, Arc<TaskBindingService>>,
    id: String,
) -> AppResult<bool> {
    debug!(id = %id, "cmd::delete_task_binding");
    service.submit_write(Write::Delete(id)).await
}

#[tauri::command]
pub async fn delete_task_binding_cascade(
    service: State<'_, Arc<TaskBindingService>>,
    id: String,
) -> AppResult<bool> {
    debug!(id = %id, "cmd::delete_task_binding_cascade");
    // fix(H3) review: 前端只发一次命令，后端原子删除自身与所有后代。
    service.submit_write(Write::DeleteCascade(id)).await
}

#[tauri::command]
pub fn query_task_bindings(
    service: State<'_, Arc<TaskBindingService>>,
    query: TaskBindingQuery,
) -> AppResult<TaskBindingQueryResult> {
    service.query(query)
}

#[tauri::command]
pub async fn register_plan_leader(
    service: State<'_, Arc<TaskBindingService>>,
    request: RegisterPlanLeaderRequest,
) -> AppResult<TaskBinding> {
    debug!("cmd::register_plan_leader");
    service.submit_write(Write::RegisterLeader(request)).await
}

#[tauri::command]
pub async fn register_plan_worker(
    service: State<'_, Arc<TaskBindingService>>,
    request: RegisterPlanWorkerRequest,
) -> AppResult<TaskBinding> {
    debug!("cmd::register_plan_worker");
    service.submit_write(Write::RegisterWorker(request)).await
}

#[tauri::command]
pub async fn register_plan_child(
    service: State<'_, Arc<TaskBindingService>>,
    request: RegisterPlanChildRequest,
) -> AppResult<TaskBinding> {
    debug!("cmd::register_plan_child");
    service.submit_write(Write::RegisterChild(request)).await
}

#[tauri::command]
pub fn get_plan_collaboration(
    service: State<'_, Arc<TaskBindingService>>,
    key: PlanCollaborationKey,
    verbose: Option<bool>,
) -> AppResult<PlanCollaboration> {
    service.get_plan_collaboration(key, verbose.unwrap_or(false))
}

#[tauri::command]
pub async fn reconcile_plan_collaboration(
    task_binding_service: State<'_, Arc<TaskBindingService>>,
    terminal_service: State<'_, Arc<TerminalService>>,
    key: PlanCollaborationKey,
    verbose: Option<bool>,
) -> AppResult<PlanCollaboration> {
    task_binding_service
        .reconcile_from_client(key, verbose.unwrap_or(false), || {
            Ok(terminal_service
                .get_all_status()?
                .into_iter()
                .map(|status| PlanLiveSession {
                    session_id: status.session_id,
                    pane_id: None,
                    tab_id: None,
                })
                .collect())
        })
        .await
}
