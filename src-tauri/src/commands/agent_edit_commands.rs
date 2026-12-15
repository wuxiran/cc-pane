use crate::services::{AcpChatService, UndoAcpFileEdit};
use crate::utils::AppResult;
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub async fn undo_acp_file_edit(
    app: tauri::AppHandle,
    chat_id: String,
    edit: UndoAcpFileEdit,
    service: State<'_, Arc<AcpChatService>>,
) -> AppResult<()> {
    if let Some(client) = super::acp_chat_commands::daemon::for_chat(&app, &service, &chat_id).await
    {
        client
            .send(
                &chat_id,
                cc_panes_api::acp_bridge_routes::DesktopAction::Undo { edit },
            )
            .await?;
        return Ok(());
    }
    service.undo_file_edit(&chat_id, edit).await
}
