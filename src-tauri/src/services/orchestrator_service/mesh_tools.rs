//! Bot 组网的 MCP 面（docs/112 §5.4）：`list_contacts` / `message_contact`。
//!
//! 调用方是 Bot 时（MCP 地址带 `acpChatId=bot-<id>`），它正在服务的远程消息的
//! traceId / hops 会接力下去，bot→bot→bot 的环被 hops≤3 与 traceId 去重截断。
use super::*;
use cc_panes_orchestrator::bot_operations as ops;
pub(super) use cc_panes_orchestrator::service::mesh_tools::{
    McpListContactsParams, McpMessageContactParams,
};

fn mesh(state: &AppState) -> Option<Arc<cc_panes_core::services::BotMeshService>> {
    ports::DesktopLateServices::of(state)?
        .bot_mesh
        .get()
        .map(|desktop| desktop.shared())
}

pub(super) async fn list_contacts(state: &AppState, params: McpListContactsParams) -> String {
    ops::list_contacts(mesh(state), params).await
}

pub(super) async fn message_contact(
    state: &AppState,
    params: McpMessageContactParams,
    caller_bot: Option<String>,
) -> String {
    ops::message_contact(mesh(state), params, caller_bot).await
}

#[cfg(test)]
#[path = "mesh_tools_tests.rs"]
mod tests;
