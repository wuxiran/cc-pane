//! Bot 管理的 MCP 面：`create_bot` / `update_bot` / `get_bot`（只在 `/mcp-full`，走 ctl）。
//!
//! 权限边界：
//! - 远程设置（`remoteShared` / `remotePolicy` / `remoteAllowKinds`）与本地自动放行
//!   （`autoApproveKinds`）**不经 MCP 设置**：新建时固定为最保守值（不共享、ask_origin、
//!   空放行），更新时一律以磁盘为准。放宽只能在桌面 UI 做——否则 agent 可以造一个
//!   全放行的 Bot 再给它发消息，绕过人工审批。参数结构 `deny_unknown_fields`，
//!   传了这些字段直接报错而不是静默忽略。
//! - 不开放删除：Bot 没有可逆的归档，删除会连家目录一起清掉（CLAUDE.md「给 MCP 开放
//!   删除前先问能不能换成可逆操作」），继续只留在 UI。
use super::*;
use crate::services::BotService;
use cc_panes_orchestrator::bot_operations as ops;
pub(super) use cc_panes_orchestrator::service::bot_tools::{
    McpCreateBotParams, McpGetBotParams, McpUpdateBotParams,
};
#[cfg(test)]
pub(super) use ops::create_draft;

fn bot_service(state: &AppState) -> Option<Arc<BotService>> {
    ports::DesktopLateServices::of(state)?.bots.get()
}

pub(super) async fn create_bot(state: &AppState, params: McpCreateBotParams) -> String {
    ops::create_bot(bot_service(state), params, || {
        emit_bots_changed(state.ui.as_ref())
    })
    .await
}

pub(super) async fn update_bot(
    state: &AppState,
    params: McpUpdateBotParams,
    caller_bot: Option<&str>,
) -> String {
    ops::update_bot(
        bot_service(state),
        params,
        || emit_bots_changed(state.ui.as_ref()),
        caller_bot,
    )
    .await
}

pub(super) fn get_bot(state: &AppState, params: McpGetBotParams) -> String {
    ops::get_bot(bot_service(state), params)
}

/// 经端口发 `bots-changed`；门控、事件名、payload、忽略错误都由
/// `bot_service::emit_changed_via`（与 `bot_service::emit_changed` 同一份）决定。
pub(super) fn emit_bots_changed(ui: &dyn ports::OrchestratorUi) {
    crate::services::bot_service::emit_changed_via(|event, payload| ui.emit(event, payload));
}

#[cfg(test)]
#[path = "bot_tools_tests.rs"]
mod tests;
