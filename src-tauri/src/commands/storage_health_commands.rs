use cc_panes_core::models::storage_health::{StorageHealth, StorageHealthSnapshot};
use std::sync::Arc;
use tauri::State;

use crate::utils::error::AppResult;

/// 启动期存储降级状态：主库/记忆库若退回内存库，前端据此常驻告警（退出即丢数据）。
#[tauri::command]
pub fn get_storage_health(
    storage_health: State<'_, Arc<StorageHealth>>,
) -> AppResult<StorageHealthSnapshot> {
    Ok(storage_health.snapshot())
}
