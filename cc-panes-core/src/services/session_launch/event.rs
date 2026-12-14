//! `orchestrator-launch-task` 事件的 payload（前端契约：字段名与序列化形状不可改）。
use super::*;

/// 前端事件 payload
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorLaunchEvent {
    pub task_id: String,
    pub session_id: String,
    pub project_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_cwd: Option<String>,
    pub project_id: String,
    pub workspace_name: Option<String>,
    pub provider_id: Option<String>,
    /// 实际用的供应商账号；前端 tab 原样记下，之后恢复 / 续接回到同一个账号。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    pub provider_selection: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_profile_id: Option<String>,
    pub workspace_path: Option<String>,
    pub title: Option<String>,
    pub resume_id: Option<String>,
    pub pane_id: Option<String>,
    pub layout_id: Option<String>,
    pub layout_name: Option<String>,
    /// 出生锚点：本次派发**预先分配**的 tab / terminal-pane id，前端必须原样采用
    /// （不要自己 `generateId`）。它们已写进 daemon 的不可变出生凭证，两侧一致
    /// 才能让会话在 app 重启后被自动接管；前端另起 id 会让凭证锚点对不上真实窗格。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_pane_id: Option<String>,
    pub cli_tool: Option<String>,
    pub runtime_kind: String,
    pub runtime_source: String,
    pub notice: Option<String>,
    pub wsl: Option<WslLaunchInfo>,
    pub ssh: Option<SshConnectionInfo>,
    /// 新会话落位方式：`"beside"`（默认，调用者 pane 旁边分屏）| `"tab"`（调用者 pane 标签页）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placement: Option<String>,
    /// 调用方（caller）所在 PTY 会话 id。
    /// 仅当本次 launch_task 由某个已知 Claude 实例发起、且能解析出其 launchId
    /// 时才会被设置；前端据此在已有 tab 中找到父 tab，给新建 tab 设置
    /// `parentTabId`，从而渲染层级编号 `#N.M`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
}
