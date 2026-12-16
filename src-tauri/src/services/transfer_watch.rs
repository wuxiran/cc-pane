//! 文件传输（docs/119）的桌面端监视：手机传上来的文件（toComputer）弹系统通知，
//! 记录有变化（新增 / 删除 / 手机确认收到）时发 `transfers-changed` 让界面刷新。
//!
//! 记录由 cc-panes-web 进程写，两进程之间没有事件通道，所以按固定间隔扫记录目录。
//! 启动时已有的上传不补通知（只通知本次运行期间新出现的）。

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use cc_panes_core::models::transfer::{human_size, TransferDirection, TransferRecord};
use cc_panes_core::services::{SettingsService, TransferService};
use tauri::{AppHandle, Emitter};
use tracing::warn;

use super::notification_service::{NotificationRequest, NotificationService};

pub const TRANSFERS_CHANGED_EVENT: &str = "transfers-changed";
const POLL_INTERVAL: Duration = Duration::from_secs(3);

/// 列表签名：id + 确认收到的设备数。变了才发刷新事件。
pub fn signature(records: &[TransferRecord]) -> String {
    let mut parts: Vec<String> = records
        .iter()
        .map(|r| format!("{}:{}", r.id, r.delivered_to.len()))
        .collect();
    parts.sort_unstable();
    parts.join("|")
}

/// 这次扫描里新出现的上传（不在 `seen` 里的 toComputer）。
pub fn new_uploads<'a>(
    records: &'a [TransferRecord],
    seen: &HashSet<String>,
) -> Vec<&'a TransferRecord> {
    records
        .iter()
        .filter(|r| r.direction == TransferDirection::ToComputer && !seen.contains(&r.id))
        .collect()
}

pub fn upload_notification(record: &TransferRecord) -> NotificationRequest {
    let sender = record
        .sender_label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("手机");
    NotificationRequest {
        kind: "info".to_string(),
        title: format!("{sender} 发来 {}", record.file_name),
        body: Some(format!("{} · {}", human_size(record.size), record.path)),
        source: Some("transfer".to_string()),
        scope: None,
        dedupe_key: Some(format!("transfer:{}", record.id)),
        group_key: Some("transfers".to_string()),
        only_when_unfocused: Some(false),
        metadata: Some(serde_json::json!({
            "transferId": record.id,
            "path": record.path,
        })),
        session_id: None,
        requires_input: None,
        input_placeholder: None,
    }
}

pub fn spawn(
    app: AppHandle,
    service: Arc<TransferService>,
    notifications: Arc<NotificationService>,
    settings: Arc<SettingsService>,
) {
    tauri::async_runtime::spawn(async move {
        let mut seen: Option<HashSet<String>> = None;
        let mut last_signature = String::new();
        loop {
            let svc = service.clone();
            let records = tauri::async_runtime::spawn_blocking(move || svc.list())
                .await
                .unwrap_or_default();
            match seen.as_mut() {
                None => {
                    seen = Some(records.iter().map(|r| r.id.clone()).collect());
                }
                Some(seen) => {
                    for record in new_uploads(&records, seen) {
                        if let Err(error) =
                            notifications.trigger(&app, &settings, upload_notification(record))
                        {
                            warn!(%error, transfer = %record.id, "transfer: upload notification failed");
                        }
                    }
                    seen.extend(records.iter().map(|r| r.id.clone()));
                }
            }
            let current = signature(&records);
            if current != last_signature {
                last_signature = current;
                let _ = app.emit(TRANSFERS_CHANGED_EVENT, ());
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    });
}

#[cfg(test)]
#[path = "transfer_watch_tests.rs"]
mod tests;
