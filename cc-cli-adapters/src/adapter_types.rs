//! 适配器共用的数据类型：元信息、能力、权限请求、hook 状态、Provider 视图、命令结果

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

// ============ 类型定义 ============

/// 工具元信息
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CliToolInfo {
    pub id: String,
    pub display_name: String,
    pub executable: String,
    #[serde(default)]
    pub version_args: Vec<String>,
    #[serde(default)]
    pub installed: bool,
    pub version: Option<String>,
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<CliToolCapabilities>,
}

/// 能力声明（前端据此决定 UI 展示）
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CliToolCapabilities {
    /// 显示 Provider 子菜单
    pub supports_provider: bool,
    /// 显示 Resume 按钮
    pub supports_resume: bool,
    /// 启动时处理 MCP
    pub supports_mcp: bool,
    /// 注入 Spec prompt
    pub supports_system_prompt: bool,
    /// 支持 --add-dir
    pub supports_workspace: bool,
    /// 支持项目级 hooks 配置
    pub supports_project_hooks: bool,
    /// 支持 CC-Panes 为新会话预发确定性 session id（如 Claude/Grok 的 `--session-id`），
    /// 使 resume id 在启动前即确定，无需事后捕获
    #[serde(default)]
    pub supports_issued_session_id: bool,
    /// Supports Pi-style JSONL RPC transport (`--mode rpc`).
    #[serde(default)]
    pub supports_rpc: bool,
    /// Emits a structured result channel that can be persisted by CC-Panes.
    #[serde(default)]
    pub supports_structured_result: bool,
    /// Supports the CLI's explicit approval/bypass switch for YOLO mode.
    #[serde(default)]
    pub supports_yolo: bool,
    /// 允许被 MCP `launch_task` 编排启动。
    ///
    /// **默认 false 是有意的**：编排启动链路（prompt 注入、leader/worker 反馈、
    /// resume 绑定）需要逐个 CLI 实机验证过才放行。此前这份白名单硬编码在
    /// `orchestrator_service::parse_launch_cli_tool` 里，新增 CLI 必须记得回去改；
    /// 现在改为由 adapter 自己声明——验证过再置 true。
    #[serde(default)]
    pub supports_orchestrated_launch: bool,
    /// 消费 `adapterOptions.effort`（映射到该 CLI 的思考预算/推理档位）
    ///
    /// 以下三个 per-launch 能力位存在的理由：启动器的 chips 是**通用 UI**，对所有 CLI
    /// 一律可点。但每个 adapter 的 `build_command` 只消费自己支持的键——不支持的键被
    /// **静默丢弃**，用户选了 effort=high 却毫无效果且无任何提示。声明出来让前端置灰，
    /// 是把「这个 CLI 做不到」从隐性变成显性。
    ///
    /// **默认 false 是有意的**（同 `supports_orchestrated_launch` 的理由）：新接入的
    /// adapter 若不显式声明，UI 宁可置灰也不要撒谎说能用。
    #[serde(default)]
    pub supports_effort_option: bool,
    /// 消费 `adapterOptions.verbose`（映射到该 CLI 的详细输出 flag）
    #[serde(default)]
    pub supports_verbose_option: bool,
    /// 消费 `adapterOptions.maxTurns`（映射到该 CLI 的最大轮数 flag）
    #[serde(default)]
    pub supports_max_turns_option: bool,
    /// 兼容的 Provider 类型列表
    #[serde(default)]
    pub compatible_provider_types: Vec<String>,
}

/// Native synchronous permission-decision capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionRequestCapability {
    /// Claude Code's synchronous `PermissionRequest` hook.
    ClaudeSynchronousHook,
}

/// Security-relevant subset of a validated native permission request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StructuredPermissionRequest {
    pub tool_use_id: String,
    pub tool_name: String,
    pub tool_input: serde_json::Value,
}

/// Fail-closed reasons returned at the adapter boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionRequestValidationError {
    UnsupportedCli,
    UnsupportedEvent,
    MissingToolUseId,
    MissingToolName,
    InvalidToolInput,
}

impl std::fmt::Display for PermissionRequestValidationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::UnsupportedCli => "CLI does not support structured permission requests",
            Self::UnsupportedEvent => "hook event is not PermissionRequest",
            Self::MissingToolUseId => "tool_use_id is missing or invalid",
            Self::MissingToolName => "tool_name is missing or invalid",
            Self::InvalidToolInput => "tool_input must be a JSON object",
        })
    }
}

impl std::error::Error for PermissionRequestValidationError {}

/// CLI 经 `OSC 7501;state=…[:app=<app>]` 自报会话状态（开始 / 完成 / 等待 / 空闲）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalStateProtocol {
    /// `app=` 字段的值
    pub app: &'static str,
    /// 它自己的 PTY 里，不带 `app` 的序列是否也算它的
    pub accepts_untagged: bool,
}

/// 项目级 hook 定义
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProjectHookDefinition {
    pub name: String,
    pub label: String,
}

/// 某项目下 hook 的状态
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProjectHookStatus {
    pub name: String,
    pub label: String,
    pub enabled: bool,
    pub supported: bool,
    pub reason: Option<String>,
}

/// 远程 MCP 注入规格
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RemoteMcpSpec {
    /// `http` 或 `sse`
    pub transport: String,
    pub headers: BTreeMap<String, String>,
}

/// 供 adapter 使用的轻量 Provider 视图，避免依赖主 crate 类型
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CliProvider {
    pub id: String,
    pub name: String,
    pub provider_type: String,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub region: Option<String>,
    pub project_id: Option<String>,
    pub aws_profile: Option<String>,
    pub config_dir: Option<String>,
    /// Codex 专用：wire API（"responses" | "chat"），None = 缺省 responses（issue #46）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_wire_api: Option<String>,
    #[serde(default)]
    pub is_default: bool,
    /// 「统一关闭 Agent 遥测」对这次启动生效。没有环境变量机制的 CLI 在适配器里补启动参数
    /// （Codex：`-c analytics.enabled=false`）；有环境变量的由 core 注入环境，这里不管。
    #[serde(default)]
    pub disable_telemetry: bool,
}

/// 命令构建结果
pub struct CliCommandResult {
    pub command: String,
    pub args: Vec<String>,
    /// 需要清除的环境变量
    pub env_remove: Vec<String>,
    /// 需要注入的环境变量
    pub env_inject: HashMap<String, String>,
}
