//! ACP (Agent Client Protocol) chat transport.
//!
//! Owns adapter subprocesses (claude-agent-acp / codex-acp / grok agent stdio)
//! speaking newline-delimited JSON-RPC 2.0 over stdio. One session per chat
//! tab. The desktop and daemon both use this service.
//! The frontend renders `session/update` payloads as chat bubbles and tool
//! cards, and conversation continuity across app restarts is a later batch
//! (`session/load`).
//!
//! Prompt payloads are never logged; they may contain user code and secrets.

mod admission;
mod auth;
mod auto_approve;
pub mod bridge;
mod config_options;
pub mod edits;
mod elicitation;
pub mod event_log;
mod event_tap;
mod fork;
mod goal;
pub use goal::{ChatGoal, GoalAction, GoalOutcome};
mod handoff;
mod handshake;
mod history_meta;
pub mod journal;
mod last_prompt;
mod launch_meta;
mod message_router;
mod native;
mod ownership;
mod permission_requests;
pub mod prepared;
mod prompt;
pub use ownership::chat_is_owned;
use ownership::Ownership;
pub mod remote;
mod rewind;
mod runtime;
mod service;
pub use rewind::{RewindOutcome, RewindRequest};
mod session;
mod session_settings;
mod shutdown;
mod start;
mod steer;
pub use steer::SteerOutcome;
mod stdio;
mod transcript;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::events::EventEmitter;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::process::ChildStdin;
use tokio::sync::{oneshot, Mutex, RwLock};
use tracing::{debug, warn};

use admission::{Admission, Preambles};
pub use admission::{PromptAnnouncement, UserPrompt};
pub use auto_approve::{
    auto_approves, infer_tool_kind_from_title, pick_auto_approve_option, AUTO_APPROVE_ALL,
};
use config_options::{
    apply_config_options, mirror_into_config_options, sync_config_options_into_snapshot,
    sync_mode_update_into_snapshot,
};
pub use config_options::{config_option_id, normalize_config_options};
pub use event_tap::ChatEventStream;
use event_tap::EventTap;
pub use history_meta::agent_title_should_apply;
use history_meta::{apply_agent_title, meta_path_in, read_meta, sync_agent_title_into_meta};
use permission_requests::permission_request_key;
use shutdown::finish_after_stdout_closed;

#[cfg(test)]
use handshake::{http_to_stdio_fallback, supports_session_resume};
#[cfg(test)]
use stdio::trim_record_ending;

use crate::utils::{AppError, AppResult};

#[path = "acp_chat_service/permissions.rs"]
mod permissions;
use permissions::PendingPermissions;
#[path = "acp_chat_service/process.rs"]
pub(super) mod process;
pub(super) use process::attach_guard;
use process::AcpProcess;
#[path = "acp_chat_service/replay.rs"]
mod replay;
#[path = "acp_chat_service/turn.rs"]
mod turn;
mod usage_limit;

/// Also used by ACP lifecycle hooks. The permit stays with the blocking worker
/// if its caller is cancelled, so abandoned requests cannot bypass the bound.
pub async fn run_checkpoint_job<T: Send + 'static>(
    operation: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    static GATE: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
    let permit = GATE
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(2)))
        .clone()
        .acquire_owned()
        .await
        .map_err(|error| AppError::from(error.to_string()))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        operation()
    })
    .await
    .map_err(|error| AppError::from(error.to_string()))?
}

pub const ACP_CHAT_EVENT: &str = "acp-chat-event";

/// ACP protocol major version this client speaks (v1 stable line).
const ACP_PROTOCOL_VERSION: u64 = 1;
/// First launch may go through `npx` package download; keep this generous.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(180);
const STDERR_TAIL_LINES: usize = 80;
/// JSON-RPC "method not found".
const JSONRPC_METHOD_NOT_FOUND: i64 = -32601;
/// ACP 保留：`session/new` / `session/prompt` 需要先 `authenticate`。
const JSONRPC_AUTH_REQUIRED: i64 = -32000;

fn is_auth_required(error: &AppError) -> bool {
    error.code() == Some("ACP_AUTH_REQUIRED")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AcpChatPhase {
    Starting,
    Ready,
    Generating,
    Exited,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpChatSnapshot {
    /// CC-Panes chat identity (the pane tab id). Never a PTY session id.
    pub chat_id: String,
    pub engine_id: String,
    pub phase: AcpChatPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_session_id: Option<String>,
    /// A verified native App Server thread identity; ACP sessions never populate it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_capabilities: Option<Value>,
    /// initialize 协商出的协议版本。现在只记录不分叉——v2 stabilize 且适配器
    /// 跟进后，双版本surface的选择依据就是它（v2 迁移指南要求按连接协商）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<u64>,
    /// ACP SessionModeState（currentModeId + availableModes），引擎不支持时缺失。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<Value>,
    /// ACP SessionModelState（currentModelId + availableModels），引擎不支持时缺失。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Value>,
    /// ACP Session Config Options（`configOptions` 数组，原样透传）：模式 / 模型 /
    /// 思维深度（`thought_level`）等选择器的**真源**。`session/new` 响应、
    /// `session/set_config_option` 响应、`config_option_update` 通知三处都整表替换。
    /// 新版适配器把 mode/model 也放在这里，`modes`/`models` 只是兼容旧客户端。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_options: Option<Value>,
    /// 当前自动放行的 ACP ToolKind 集合（`*` = 全部）。前端重挂载时据此
    /// 还原权限下拉的勾选态。
    #[serde(default)]
    pub auto_approve_kinds: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 本会话启动时应用的运行配置 id（None = 系统默认）。重启 / 续接据此沿用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_profile_id: Option<String>,
    /// 「Codex」原生 App Server 起不来、自动改走 ACP 兼容模式时的原因码
    /// （`unsupported` / `startFailed` / `remote`）；界面据此显示一行提示。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport_fallback: Option<String>,
    /// 当前目标（`/goal`，见 `goal.rs`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<ChatGoal>,
    /// 引擎支持的目标动作（set / clear / pause / resume），空 = 不支持。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goal_actions: Vec<String>,
}

/// Event envelope emitted to the WebView. `payload` stays close to the wire:
/// unknown ACP update variants must reach the frontend for honest degraded
/// rendering instead of being dropped here.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpChatEvent {
    pub chat_id: String,
    pub kind: String,
    pub payload: Value,
}

/// 一个仍在等待的权限请求的身份：会话进程实例 + toolCallId。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionBinding {
    pub instance_id: String,
    pub tool_call_id: Option<String>,
}

/// Launch details resolved in Rust. Never accept an executable path from the
/// WebView; the command layer resolves a trusted engine registry entry.
#[derive(Debug, Clone)]
pub struct AcpLaunchSpec {
    pub engine_id: String,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: String,
    /// ACP McpServer entries (http variants are filtered out when the agent
    /// does not advertise `mcpCapabilities.http`). Built in Rust — the WebView
    /// never supplies MCP endpoints or tokens.
    pub mcp_servers: Vec<Value>,
    /// Resume an existing ACP conversation via `session/load` when the agent
    /// advertises `loadSession`. Falls back to a fresh session otherwise.
    pub resume_acp_session_id: Option<String>,
    pub fork_acp_session_id: Option<String>,
    /// 自动放行的 ACP ToolKind 集合：命中的 `session/request_permission` 自动
    /// 选第一个 allow 选项，不弹审批卡。`*` = 全部（Automations 的 headless
    /// 会话）；交互式 chat 由用户在权限下拉里按类勾选，空 = 每次都问。
    pub auto_approve_kinds: Vec<String>,
    /// 在 SSH 机器上跑（`command`/`args` 已改写成 ssh 调用，`cwd` 是远端绝对路径）。
    pub remote: Option<remote::AcpRemoteTarget>,
    /// 引擎声明的额外环境变量（内置表或 engines.json / ACP 注册表条目）。
    pub env: Vec<(String, String)>,
    /// 先从继承环境里删掉的变量（运行配置的托管供应商清冲突凭证）。在 `env` 之前应用。
    pub env_remove: Vec<String>,
    /// 应用的运行配置 id（写进快照与历史 meta，重启 / 续接沿用）。
    pub launch_profile_id: Option<String>,
    /// 自动降级原因（见 [`AcpChatSnapshot::transport_fallback`]）。
    pub transport_fallback: Option<String>,
}

type PendingResult = Result<Value, Value>;

struct AcpChatSession {
    prepared: Option<prepared::Grant>,
    allow_auth: bool,
    owner: parking_lot::Mutex<Option<Ownership>>,
    chat_id: String,
    app: Arc<dyn EventEmitter>,
    snapshot: RwLock<AcpChatSnapshot>,
    stdin: Mutex<ChildStdin>,
    process: AcpProcess,
    /// Serialize prompt admission/sending, cancellation and turn completion.
    turn_control: Mutex<()>,
    /// 本回合已请求停止、还没真正结束。远端会话没有 `active_run`，所以单独记。
    turn_cancelled: std::sync::atomic::AtomicBool,
    /// Our outgoing JSON-RPC requests awaiting a response, keyed by id.
    pending: Mutex<HashMap<u64, oneshot::Sender<PendingResult>>>,
    next_request_id: AtomicU64,
    /// agent 在 initialize 里声明了 `_meta.steering.supported`（见 `steer.rs`）。
    steering: std::sync::atomic::AtomicBool,
    /// 最近一次 `_claude/rateLimit`，回合失败时判断是不是额度用尽。
    rate_limit: std::sync::Mutex<usage_limit::ClaudeRateLimit>,
    /// Incoming `session/request_permission` request ids awaiting the user.
    /// On cancel we MUST answer them all with the `cancelled` outcome.
    pending_permissions: PendingPermissions,
    pending_elicitations: elicitation::PendingElicitations,
    stderr_tail: Mutex<VecDeque<String>>,
    /// 自动放行策略（ToolKind 集合，`*` = 全部）。会话中可改，读写都在
    /// 微秒级临界区里，用同步锁即可。
    auto_approve_kinds: std::sync::RwLock<Vec<String>>,
    /// 本回合专用的自动放行集合（[`admission::Admission`] 带进来），优先于会话级
    /// 设置；占回合时挂上，回合收尾（`run_turn` 拿到 turn_control 后）清掉。
    turn_auto_approve: std::sync::Mutex<Option<Vec<String>>>,
    /// toolCallId → kind，从 `tool_call` / `tool_call_update` 流里记下来，供
    /// 权限请求自身不带 kind 时回查（有界，满了整体清空）。
    tool_kinds: std::sync::Mutex<HashMap<String, String>>,
    edits: std::sync::Mutex<edits::ObservedEdits>,
    /// 历史 meta 目录（`session_info_update` 的 agent 标题要写回去）。
    chats_dir: PathBuf,
    /// 回合结束/失败的外部通知钩子（服务级共享，lib.rs 注入桌面通知）。
    turn_notifier: Arc<std::sync::RwLock<Option<AcpTurnNotifier>>>,
    /// agent 经 `terminal/*` 开的子进程（客户端能力），会话结束时全部回收。
    terminals: Arc<super::acp_client_ops::AcpTerminalManager>,
    /// 会话 cwd（`terminal/create` 不带 cwd 时的默认目录）。远端会话里是对方机器上的路径。
    cwd: PathBuf,
    /// 远端会话：本机文件读写、终端、检查点、撤销编辑一律不可用。
    remote: bool,
    journal: journal::RunJournal,
    checkpoints: Arc<crate::services::TurnCheckpointService>,
    active_run: std::sync::Mutex<Option<runtime::ActiveRun>>,
    client_writes: Arc<RwLock<()>>,
    /// 进程内事件旁路（服务级共享）：Bot 运行时据此收集回复，不依赖 webview。
    event_tap: EventTap,
    /// 本进程实例的身份。ACP 的 requestKey 是 JSON-RPC id（`n7`），换进程会重来，
    /// 外部审批（IM 按钮）必须同时核对实例。
    instance_id: String,
}

/// Manages independent ACP adapter subprocesses, one per chat tab.
/// 回合结束/失败通知钩子。`detail`：成功 = stopReason，失败 = 错误文本。
pub struct AcpTurnNotice {
    pub chat_id: String,
    pub engine_id: String,
    pub detail: String,
    pub is_error: bool,
}

pub type AcpTurnNotifier = Box<dyn Fn(AcpTurnNotice) + Send + Sync>;

pub struct AcpChatService {
    allow_auth: bool,
    lifecycles: std::sync::Mutex<HashMap<String, std::sync::Weak<Mutex<()>>>>,
    native_sessions: RwLock<HashMap<String, Arc<native::Session>>>,
    sessions: RwLock<HashMap<String, Arc<AcpChatSession>>>,
    /// 会话历史元数据目录（`<data>/agent-chats/`）。按 **acpSessionId** 落
    /// 一个 JSON——那才是稳定的对话身份；chatId 是 tab 的运行时身份，
    /// 同一对话可以被不同 tab 先后续接（docs/69 的 id 语义教训）。
    chats_dir: PathBuf,
    turn_notifier: Arc<std::sync::RwLock<Option<AcpTurnNotifier>>>,
    /// 侧车资源目录（app setup 阶段登记，镜像 TerminalService 同名字段）：
    /// 解析 cc-panes-ctl 路径用——CC_PANES_CTL 注入与 http MCP 降级 stdio 都靠它。
    sidecar_resource_dir: std::sync::RwLock<Option<PathBuf>>,
    journal: journal::RunJournal,
    checkpoints: Arc<crate::services::TurnCheckpointService>,
    event_tap: EventTap,
    /// chatId → 下一条 prompt 的隐藏前言（Bot 人设在项目 cwd 模式下的注入口；
    /// ACP 没有 system prompt 字段）。回合被接纳时才取走。
    preambles: Arc<Preambles>,
    /// Daemon only: chat starts and turns hold a ticket so an idle shutdown
    /// cannot begin between its check and a new turn.
    hosted_work: std::sync::OnceLock<crate::services::hosted_work::HostedWork>,
}

fn unix_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "acp_chat_service_tests.rs"]
mod tests;
