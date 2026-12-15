//! Desktop event delivery and native engine preparation for the shared bot service.
pub use cc_panes_core::services::bot_service::*;
use serde_json::Value;
use std::sync::Arc;
use tauri::{AppHandle, Emitter};

pub(crate) fn runtime(app: &AppHandle) -> BotRuntime {
    let handle = app.clone();
    BotRuntime {
        runtime: tauri::async_runtime::handle().inner().clone(),
        events: Arc::new(crate::emitter::TauriEmitter::new(app.clone())),
        prepare_dsh: Some(Arc::new(move |mut spec| {
            let app = handle.clone();
            Box::pin(async move {
                crate::commands::prepare_dsh_launch(&app, &mut spec).await?;
                Ok(spec)
            })
        })),
    }
}

pub fn emit_changed(app: &AppHandle) {
    emit_changed_via(|event, payload| app.emit(event, payload));
}

/// `bots-changed` 的唯一发送策略：webview 允许时广播 [`BOTS_CHANGED_EVENT`]（payload `null`），
/// 忽略发送错误。[`emit_changed`] 与编排器端口（`bot_tools::emit_bots_changed`）都走这里。
pub(crate) fn emit_changed_via<E>(emit: impl FnOnce(&str, &Value) -> Result<(), E>) {
    if crate::webview_reliability::webview_emits_allowed() {
        let _ = emit(BOTS_CHANGED_EVENT, &Value::Null);
    }
}

#[cfg(test)]
#[path = "bot_service_tests.rs"]
mod tests;
