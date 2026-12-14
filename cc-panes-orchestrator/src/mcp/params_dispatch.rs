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
    /// 模型 ID
    #[serde(rename = "modelId")]
    pub model_id: Option<String>,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(value: serde_json::Value) -> std::result::Result<McpLaunchTaskParams, String> {
        serde_json::from_value(value).map_err(|error| error.to_string())
    }

    #[test]
    fn internal_fields_are_never_accepted_from_callers() {
        // 内部字段无论用 camelCase 还是 snake_case 传进来都被忽略，保持默认值。
        let params = parse(serde_json::json!({
            "projectPath": "/p",
            "dispatchBindingId": "b", "dispatch_binding_id": "b",
            "dispatchTaskId": "t", "dispatch_task_id": "t",
            "adapterOptions": { "x": 1 }, "adapter_options": { "x": 1 },
            "allowResumeWithPrompt": true, "allow_resume_with_prompt": true,
            "bindingMetadata": { "k": "v" }, "binding_metadata": { "k": "v" },
            "inheritedParentTabId": "tab", "inherited_parent_tab_id": "tab",
            "dispatchOrigin": "workflow", "dispatch_origin": "workflow",
            "inheritedAttribution": { "parentChatId": "c" },
            "inherited_attribution": { "parent_chat_id": "c" },
            "launchFence": { "epoch": 1 }, "launch_fence": { "epoch": 1 },
        }))
        .unwrap();
        assert_eq!(params.project_path, "/p");
        assert!(params.dispatch_binding_id.is_none());
        assert!(params.dispatch_task_id.is_none());
        assert!(params.adapter_options.is_none());
        assert!(!params.allow_resume_with_prompt);
        assert!(params.binding_metadata.is_none());
        assert!(params.inherited_parent_tab_id.is_none());
        assert!(params.dispatch_origin.is_none());
        assert!(params.inherited_attribution.is_none());
        assert!(params.launch_fence.is_none());
    }

    #[test]
    fn minimal_params_default_every_optional_field() {
        let params = parse(serde_json::json!({ "projectPath": "/p" })).unwrap();
        assert!(params.prompt.is_none());
        assert!(params.provider_account_id.is_none());
        assert!(params.result_schema.is_none());
        assert!(params.cli_tool.is_none());
        assert!(params.parent_binding_id.is_none());
        assert!(params.parent_session_id.is_none());
    }

    #[test]
    fn wire_names_are_camel_case_only_without_snake_case_aliases() {
        let params = parse(serde_json::json!({
            "projectPath": "/p",
            "providerAccountId": "acct",
            "resultSchema": { "type": "object" },
            "parentBindingId": "pb",
            "cliTool": "codex",
            "cwd": "/w",
        }))
        .unwrap();
        assert_eq!(params.provider_account_id.as_deref(), Some("acct"));
        assert_eq!(
            params.result_schema,
            Some(serde_json::json!({ "type": "object" }))
        );
        assert_eq!(params.parent_binding_id.as_deref(), Some("pb"));
        assert_eq!(params.cli_tool.as_deref(), Some("codex"));
        assert_eq!(params.cwd.as_deref(), Some("/w"));

        // snake_case 不是别名：必填的 projectPath 缺失即报错，可选字段被忽略。
        let error = parse(serde_json::json!({ "project_path": "/p" })).unwrap_err();
        assert!(error.contains("projectPath"), "{error}");
        let params = parse(serde_json::json!({
            "projectPath": "/p",
            "provider_account_id": "acct",
            "parent_binding_id": "pb",
        }))
        .unwrap();
        assert!(params.provider_account_id.is_none());
        assert!(params.parent_binding_id.is_none());
    }
}
