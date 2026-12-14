//! Bot 组网的 MCP 工具声明：`list_contacts` / `message_contact`（docs/123 S8b-0 自 src-tauri
//! `mesh_tools.rs` 搬来）。参数类型与 `#[tool]` 声明在这里，函数体只在桌面
//! （`LocalDesktopTools`），经 [`UiToolHost`](super::host_surface::UiToolHost) 调用。
use super::host_surface::UiToolInvocation;
use super::*;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpListContactsParams {
    /// true = 不用缓存，立刻重新询问每台已配对电脑
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpMessageContactParams {
    /// 目标电脑：list_contacts 返回的 deviceId，或电脑名；省略 / "local" = 本机
    #[serde(default)]
    pub device: Option<String>,
    /// 目标 Bot：id 或名字
    pub bot: String,
    /// 消息正文
    pub text: String,
    /// 是否等待回复（默认 true）
    #[serde(default, rename = "waitReply")]
    pub wait_reply: Option<bool>,
    /// 最多等多少秒（默认 300，上限 1800）
    #[serde(default, rename = "timeoutSecs")]
    pub timeout_secs: Option<u64>,
}

#[tool_router(router = mesh_tool_router, vis = "pub")]
impl McpToolHandler {
    /// Bot 通讯录：本机 Bot + 各已配对电脑上共享的 Bot（按电脑分组，含在线状态 / deviceId / 远程权限档）。
    /// 给其中某个 Bot 发消息用 message_contact。
    #[tool]
    async fn list_contacts(
        &self,
        call: UiToolInvocation,
        Parameters(_): Parameters<McpListContactsParams>,
    ) -> std::result::Result<String, String> {
        self.run_ui_tool(call).await
    }

    /// 给通讯录里的 Bot（本机或其他电脑）发一条消息，默认等它回复（status=done 时 reply 为回复正文）。
    /// device 省略 = 本机；status=waiting_permission 表示对方 Bot 在等审批（由发起方电脑上的人处理）。
    /// 转发链最多 3 跳，同一条对话回到已经过的 Bot 会被拒绝（MESH_LOOP_DETECTED）。
    #[tool]
    async fn message_contact(
        &self,
        call: UiToolInvocation,
        Parameters(_): Parameters<McpMessageContactParams>,
    ) -> std::result::Result<String, String> {
        self.run_ui_tool(call).await
    }
}
