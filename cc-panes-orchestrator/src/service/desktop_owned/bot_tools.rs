//! Bot 管理的 MCP 工具声明：`create_bot` / `update_bot` / `get_bot`（docs/123 S8b-0 自 src-tauri
//! `bot_tools.rs` 搬来）。参数类型与 `#[tool]` 声明在这里，函数体只在桌面
//! （`LocalDesktopTools`），经 [`UiToolHost`](super::host_surface::UiToolHost) 调用。
use super::host_surface::UiToolInvocation;
use super::*;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpCreateBotParams {
    /// Bot 名字（必填，≤40 字）
    pub name: String,
    /// ACP 引擎 id（如 claude / codex / gemini，或 engines.json 自定义的）
    pub engine_id: String,
    /// 人设 / 系统提示（≤20000 字）
    #[serde(default)]
    pub persona: Option<String>,
    /// 绑定的项目目录（须已存在）；省略 = 住在 Bot 自己的家目录
    #[serde(default)]
    pub cwd: Option<String>,
    /// 头像：单个 emoji；省略 = 用名字首字
    #[serde(default)]
    pub avatar: Option<String>,
    /// 头像底色（CSS 颜色）
    #[serde(default)]
    pub color: Option<String>,
    /// 桌宠形象 id（ccchan 皮肤）；省略 = 默认角色
    #[serde(default)]
    pub pet_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpUpdateBotParams {
    /// 目标 Bot：id 或名字
    pub bot: String,
    #[serde(default)]
    pub name: Option<String>,
    /// 改引擎会结束当前线程，下次对话是新会话
    #[serde(default)]
    pub engine_id: Option<String>,
    #[serde(default)]
    pub persona: Option<String>,
    /// 改目录会结束当前线程；空串 = 改回 Bot 家目录
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    /// 空串 = 恢复默认角色
    #[serde(default)]
    pub pet_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpGetBotParams {
    /// 目标 Bot：id 或名字
    pub bot: String,
}

#[tool_router(router = bot_tool_router, vis = "pub")]
impl McpToolHandler {
    /// 新建本机 Bot（常驻 ACP 对话：名字 + 引擎 + 人设 + 可选工作目录）。返回 botId / chatId。
    /// 新建的 Bot 不共享给其他设备、不自动放行工具；远程权限 / 自动放行只能在桌面 UI 改。
    #[tool]
    async fn create_bot(
        &self,
        call: UiToolInvocation,
        Parameters(_): Parameters<McpCreateBotParams>,
    ) -> std::result::Result<String, String> {
        self.run_ui_tool(call).await
    }

    /// 修改本机 Bot 的名字 / 人设 / 引擎 / 工作目录 / 头像，只改传了的字段。
    /// 改引擎或目录会结束当前线程；远程权限与自动放行不能经此修改，也没有删除工具（删除只在 UI）。
    #[tool]
    async fn update_bot(
        &self,
        call: UiToolInvocation,
        Parameters(_): Parameters<McpUpdateBotParams>,
    ) -> std::result::Result<String, String> {
        self.run_ui_tool(call).await
    }

    /// 读本机某个 Bot 的完整设置（人设、引擎、目录、远程权限档），按 id 或名字查。
    #[tool]
    async fn get_bot(
        &self,
        call: UiToolInvocation,
        Parameters(_): Parameters<McpGetBotParams>,
    ) -> std::result::Result<String, String> {
        self.run_ui_tool(call).await
    }
}
