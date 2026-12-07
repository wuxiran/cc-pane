//! 手机 ⇄ 电脑文件传输（docs/119）的桌面端命令：传输记录列表、发到手机、删除记录。
//!
//! 记录文件与 cc-panes-web 进程共用（`<data_dir>/transfers/records/`）；推送由 web 进程的
//! 后台任务补发，所以这里只负责写记录。

use std::sync::Arc;

use cc_panes_core::models::transfer::TransferView;
use cc_panes_core::services::{CreateToPhone, TransferService};
use tauri::State;
use tracing::{debug, info};

use crate::utils::{AppError, AppResult};

#[tauri::command]
pub async fn transfer_list(
    service: State<'_, Arc<TransferService>>,
) -> AppResult<Vec<TransferView>> {
    debug!("cmd::transfer_list");
    let service = service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        service
            .list()
            .into_iter()
            .map(|record| record.view(None))
            .collect()
    })
    .await
    .map_err(|error| AppError::from(error.to_string()))
}

#[tauri::command]
pub async fn transfer_send_to_phone(
    service: State<'_, Arc<TransferService>>,
    path: String,
    device_id: Option<String>,
    note: Option<String>,
) -> AppResult<TransferView> {
    info!(path = %path, device = ?device_id, "cmd::transfer_send_to_phone");
    let service = service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        service.create_to_phone(CreateToPhone {
            path,
            device_id,
            note,
            sender: Some("desktop".to_string()),
            sender_label: None,
        })
    })
    .await
    .map_err(|error| AppError::from(error.to_string()))?
    .map(|record| record.view(None))
    .map_err(|error| AppError::from(error.to_string()))
}

#[tauri::command]
pub async fn transfer_delete(
    service: State<'_, Arc<TransferService>>,
    id: String,
) -> AppResult<bool> {
    info!(id = %id, "cmd::transfer_delete");
    let service = service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || service.delete(&id))
        .await
        .map_err(|error| AppError::from(error.to_string()))?
        .map_err(|error| AppError::from(format!("{error:#}")))
}
