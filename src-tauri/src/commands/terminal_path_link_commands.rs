use std::sync::Arc;

use serde::Deserialize;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

// 显式用 `_for_desktop` 变体：它比 web 路由用的 resolve_terminal_path_link 多放行
// 「显式绝对路径（含本机 ~）」的项目外目标（core 侧 ExplicitAbsolute scope）。
// 不做别名——放宽了安全边界的选择必须在调用点可见。
use crate::services::{
    resolve_terminal_path_link_for_desktop, ResolvedTerminalPathLink, TerminalBackend,
    TerminalBackendState, TerminalLinkContext, TerminalPathKind,
};
use crate::utils::error::AppError;
use crate::utils::AppResult;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TerminalPathDesktopAction {
    OpenDefault,
    Reveal,
}

fn resolve_authorized_path(
    backend: &dyn TerminalBackend,
    session_id: &str,
    raw_path: &str,
) -> AppResult<ResolvedTerminalPathLink> {
    resolve_authorized_context(backend.terminal_link_context(session_id)?, raw_path)
}

fn resolve_authorized_context(
    context: Option<TerminalLinkContext>,
    raw_path: &str,
) -> AppResult<ResolvedTerminalPathLink> {
    let context = context.ok_or_else(|| {
        AppError::coded(
            "TERMINAL_PATH_CONTEXT_UNAVAILABLE",
            "The terminal path context is unavailable",
        )
    })?;
    resolve_terminal_path_link_for_desktop(&context, raw_path)
}

fn validate_desktop_action(
    kind: TerminalPathKind,
    action: TerminalPathDesktopAction,
) -> AppResult<()> {
    if matches!(action, TerminalPathDesktopAction::OpenDefault) && kind != TerminalPathKind::File {
        return Err(AppError::coded(
            "TERMINAL_PATH_ACTION_UNSUPPORTED",
            "Default application actions require a file",
        ));
    }
    Ok(())
}

fn resolve_authorized_action_context(
    context: Option<TerminalLinkContext>,
    raw_path: &str,
    action: TerminalPathDesktopAction,
) -> AppResult<ResolvedTerminalPathLink> {
    let resolved = resolve_authorized_context(context, raw_path)?;
    validate_desktop_action(resolved.kind, action)?;
    Ok(resolved)
}

fn resolve_authorized_action(
    backend: &dyn TerminalBackend,
    session_id: &str,
    raw_path: &str,
    action: TerminalPathDesktopAction,
) -> AppResult<ResolvedTerminalPathLink> {
    resolve_authorized_action_context(backend.terminal_link_context(session_id)?, raw_path, action)
}

fn map_desktop_action_result<E>(result: Result<(), E>) -> AppResult<()> {
    result.map_err(|_| {
        AppError::coded(
            "TERMINAL_PATH_ACTION_FAILED",
            "The desktop path action failed",
        )
    })
}

#[tauri::command]
pub async fn resolve_terminal_path_link(
    service: State<'_, Arc<TerminalBackendState>>,
    session_id: String,
    raw_path: String,
) -> AppResult<ResolvedTerminalPathLink> {
    let backend = service.backend();
    tauri::async_runtime::spawn_blocking(move || {
        resolve_authorized_path(backend.as_ref(), &session_id, &raw_path)
    })
    .await
    .map_err(|error| AppError::from(error.to_string()))?
}

#[tauri::command]
pub async fn run_terminal_path_link_action(
    app: AppHandle,
    service: State<'_, Arc<TerminalBackendState>>,
    session_id: String,
    raw_path: String,
    action: TerminalPathDesktopAction,
) -> AppResult<()> {
    let backend = service.backend();
    tauri::async_runtime::spawn_blocking(move || {
        let resolved =
            resolve_authorized_action(backend.as_ref(), &session_id, &raw_path, action)?;
        let opener = app.opener();

        map_desktop_action_result(match action {
            TerminalPathDesktopAction::OpenDefault if resolved.kind == TerminalPathKind::File => {
                opener.open_path(resolved.canonical_path.clone(), None::<&str>)
            }
            TerminalPathDesktopAction::OpenDefault => unreachable!("validated above"),
            TerminalPathDesktopAction::Reveal if resolved.kind == TerminalPathKind::File => {
                opener.reveal_item_in_dir(&resolved.canonical_path)
            }
            TerminalPathDesktopAction::Reveal => {
                opener.open_path(resolved.canonical_path.clone(), None::<&str>)
            }
        })?;

        tracing::info!(action = ?action, runtime = %resolved.runtime_kind, "terminal path action completed");
        Ok(())
    })
    .await
    .map_err(|error| AppError::from(error.to_string()))?
}

#[cfg(test)]
#[path = "terminal_path_link_commands_tests.rs"]
mod tests;
