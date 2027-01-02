//! MCP 参数结构体：派发与启动（`dispatch_task` / `launch_task` 共用的 `McpLaunchTaskParams`）。
use super::params_session::notification_metadata_schema;
use crate::dispatch_attribution;
use serde::Deserialize;
use std::collections::HashMap;

/// MCP 工具参数

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpLaunchTaskParams {
    /// 已注册的项目路径
    #[serde(rename = "projectPath")]
    pub project_path: String,
    /// 任务 prompt；resume 时可不传
    pub prompt: Option<String>,
    /// Provider ID
    #[serde(rename = "providerId")]
    pub provider_id: Option<String>,
    /// 供应商账号 ID；resume / fork 省略时沿用源会话的账号
    #[serde(default, rename = "providerAccountId")]
    pub provider_account_id: Option<String>,
    /// 模型 ID（只作用于本次会话，不改 CLI 的全局设置）
    #[serde(rename = "modelId")]
    pub model_id: Option<String>,
    /// 推理强度 low / medium / high / xhigh / max（只作用于本次会话）。模型或 CLI 做不到时
    /// 回执的 `launchWarnings` 说明实际用了什么。
    #[serde(default)]
    pub effort: Option<String>,
    /// 真实启动目录，省略时使用 projectPath；独立于工作空间配置根。
    pub cwd: Option<String>,
    /// default / bypassPermissions；省略继承 profile，bypass 受 allowMcpYoloProfiles 门控。
    #[serde(rename = "permissionMode")]
    pub permission_mode: Option<String>,
    /// inherit / explicit / none
    #[serde(rename = "providerSelection")]
    pub provider_selection: Option<String>,
    /// 启动配置 ID，优先于工作空间绑定
    #[serde(rename = "profileId")]
    pub profile_id: Option<String>,
    /// 标签标题
    pub title: Option<String>,
    /// 工作空间名
    #[serde(rename = "workspaceName")]
    pub workspace_name: Option<String>,
    /// local / wsl / ssh
    #[serde(rename = "runtimeKind")]
    pub runtime_kind: Option<String>,
    /// 要恢复的会话 ID（list_resume_sessions / list_launch_history）
    #[serde(rename = "resumeId")]
    pub resume_id: Option<String>,
    /// 要分叉的会话 ID：新会话继承它的完整历史、拿到自己的会话 ID，原会话不受影响。
    /// 可同时传 prompt 作为分支的第一条消息；与 resumeId 互斥。仅 claude / codex，不支持 ssh。
    #[serde(rename = "forkSessionId")]
    pub fork_session_id: Option<String>,
    /// 目标面板 ID（list_panes）
    #[serde(rename = "paneId")]
    pub pane_id: Option<String>,
    /// 目标布局 ID
    #[serde(rename = "layoutId")]
    pub layout_id: Option<String>,
    /// 目标布局名，不存在则新建
    #[serde(rename = "layoutName")]
    pub layout_name: Option<String>,
    /// CLI：claude（默认）/ codex / …
    #[serde(rename = "cliTool")]
    pub cli_tool: Option<String>,
    /// beside（默认）/ tab / silent
    #[serde(rename = "placement")]
    pub placement: Option<String>,
    /// 父 TaskBinding ID（成为其子任务）
    #[serde(rename = "parentBindingId")]
    pub parent_binding_id: Option<String>,
    /// 父终端会话 ID（调用方没有 bindingId 时用）
    #[serde(rename = "parentSessionId")]
    pub parent_session_id: Option<String>,
    /// Internal dispatch context. This is never accepted from MCP callers;
    /// `dispatch_task` sets it after the durable TaskBinding exists.
    #[serde(skip)]
    #[schemars(skip)]
    pub dispatch_binding_id: Option<String>,
    #[serde(skip)]
    #[schemars(skip)]
    pub dispatch_task_id: Option<String>,
    /// Internal only. Filled by `cursor_bridge`; never accepted from MCP callers.
    #[serde(skip)]
    #[schemars(skip)]
    pub adapter_options: Option<HashMap<String, serde_json::Value>>,
    /// Internal only. Cursor Bridge continue may resume and send a new prompt.
    #[serde(skip)]
    #[schemars(skip)]
    pub allow_resume_with_prompt: bool,
    /// 可选：结构化结果的 JSON Schema；worker 完成时经 update_task_binding.result 交回
    #[serde(default, rename = "resultSchema")]
    #[schemars(schema_with = "notification_metadata_schema")]
    pub result_schema: Option<serde_json::Value>,
    /// Internal only: extra metadata merged into the dispatched binding (workflow receipt).
    #[serde(skip)]
    #[schemars(skip)]
    pub binding_metadata: Option<serde_json::Value>,
    /// Internal only: dispatcher tab id carried over from an earlier envelope (retry),
    /// used when the live caller tab can no longer be resolved.
    #[serde(skip)]
    #[schemars(skip)]
    pub inherited_parent_tab_id: Option<String>,
    /// Internal only: origin of an internal dispatch (workflow stage / retry).
    #[serde(skip)]
    #[schemars(skip)]
    pub dispatch_origin: Option<cc_panes_core::models::TaskDispatchOrigin>,
    /// Internal only: chat parent / title carried over from an earlier envelope (retry).
    #[serde(skip)]
    #[schemars(skip)]
    pub inherited_attribution: Option<dispatch_attribution::InheritedAttribution>,
    /// Internal only: the dispatching host's lease fence for a workflow job
    /// (docs/123 §5.6, S4). Checked before and after the session is created.
    #[serde(skip)]
    #[schemars(skip)]
    pub launch_fence: Option<cc_panes_core::services::session_launch::LaunchFence>,
}

/// `effort` 参数：空 = 不指定；其余必须是 CLI 通用的五档之一（大小写不敏感），
/// 不认识的值直接报错，不静默忽略。
pub fn normalized_effort(effort: Option<&str>) -> std::result::Result<Option<String>, String> {
    let Some(effort) = effort.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let normalized = effort.to_ascii_lowercase();
    if matches!(
        normalized.as_str(),
        "low" | "medium" | "high" | "xhigh" | "max"
    ) {
        Ok(Some(normalized))
    } else {
        Err(format!(
            "effort '{effort}' 无效：可选 low / medium / high / xhigh / max"
        ))
    }
}

#[cfg(test)]
#[path = "params_dispatch_tests.rs"]
mod tests;
