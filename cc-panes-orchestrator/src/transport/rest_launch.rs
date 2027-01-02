//! REST 启动与查询的请求 / 响应 DTO（`/api/launch-task`、`/api/projects`；docs/123 S6 自
//! src-tauri `transport/rest_launch.rs` 搬入，handler 仍在宿主）。
use serde::{Deserialize, Serialize};

/// 启动任务请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchTaskRequest {
    pub project_path: String,
    /// 要注入的 prompt（任务描述）。resume 时可不传。
    pub prompt: Option<String>,
    pub provider_id: Option<String>,
    /// 供应商账号 ID。resume 时省略 = 沿用那次会话记下的账号；账号已删除则启动失败。
    #[serde(default)]
    pub provider_account_id: Option<String>,
    pub model_id: Option<String>,
    /// Real launch directory. Omitted dispatches use projectPath, not workspacePath.
    pub cwd: Option<String>,
    pub permission_mode: Option<String>,
    pub profile_id: Option<String>,
    pub provider_selection: Option<String>,
    pub workspace_name: Option<String>,
    pub workspace_path: Option<String>,
    /// 本次启动运行环境：local / wsl / ssh。未传时保持旧行为，使用 workspace.defaultEnvironment。
    #[serde(alias = "runtime", alias = "environment")]
    pub runtime_kind: Option<String>,
    pub title: Option<String>,
    /// 恢复指定 Claude 会话（传入 session UUID）
    pub resume_id: Option<String>,
    /// 指定目标面板 ID（可选，不指定则使用活跃面板。通过 list_panes 获取可用面板）
    pub pane_id: Option<String>,
    /// 指定目标布局 ID（可选，通过 list_panes 获取可用布局）
    pub layout_id: Option<String>,
    /// 指定目标布局名称（可选；前端不存在时会自动创建）
    pub layout_name: Option<String>,
    /// CLI 工具类型。支持所有已注册的内置 CLI，默认 `"claude"`。
    pub cli_tool: Option<String>,
    /// 新会话落位方式：`"beside"`（默认，调用者 pane 旁边分屏）| `"tab"`（调用者 pane 标签页）。
    pub placement: Option<String>,
}

/// 启动任务响应
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct LaunchTaskResponse {
    pub task_id: String,
    pub session_id: String,
    pub status: String,
    pub runtime_kind: String,
    pub runtime_source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_profile_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    /// 这次启动实际用的供应商和账号（成对）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_account_id: Option<String>,
    /// 非致命启动提示：请求的模型 / 推理强度没有原样生效等（见 `LaunchOutcome`）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub launch_warnings: Vec<String>,
}

/// 项目信息
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInfo {
    pub id: String,
    pub name: String,
    pub path: String,
    pub workspace_name: Option<String>,
}

/// 项目列表响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectsResponse {
    pub projects: Vec<ProjectInfo>,
}
