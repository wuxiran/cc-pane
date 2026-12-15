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
pub mod bridge;
pub mod edits;
mod elicitation;
pub mod event_log;
mod event_tap;
mod fork;
mod handoff;
pub mod journal;
mod launch_meta;
mod native;
mod ownership;
pub mod prepared;
pub use ownership::chat_is_owned;
use ownership::Ownership;
pub mod remote;
mod runtime;
mod transcript;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::events::EventEmitter;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::{oneshot, Mutex, RwLock};
use tracing::{debug, warn};

use admission::{Admission, Preambles};
pub use admission::{PromptAnnouncement, UserPrompt};
pub use event_tap::ChatEventStream;
use event_tap::EventTap;

use crate::services::process_guard::{self, ProcessGuard};
use crate::utils::no_window_tokio_command;
use crate::utils::{AppError, AppResult};

#[path = "acp_chat_service/permissions.rs"]
mod permissions;
use permissions::{PendingPermissions, PermissionResolution};
#[path = "acp_chat_service/process.rs"]
pub(super) mod process;
use process::AcpProcess;
#[path = "acp_chat_service/replay.rs"]
mod replay;
#[path = "acp_chat_service/turn.rs"]
mod turn;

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
}

/// 通配：自动放行所有权限请求（Automations 无人值守 / 用户显式 YOLO）。
pub const AUTO_APPROVE_ALL: &str = "*";

/// 权限请求是否命中自动放行策略。`kinds` 是 ACP ToolKind 集合（read /
/// edit / execute / fetch …）；请求未带 kind 时归入 `other`——适配器省略
/// kind 的多半是自定义/MCP 工具，用户勾了「其他」才放。
pub fn auto_approves(kinds: &[String], tool_kind: Option<&str>) -> bool {
    if kinds.is_empty() {
        return false;
    }
    if kinds.iter().any(|kind| kind == AUTO_APPROVE_ALL) {
        return true;
    }
    let effective = tool_kind.filter(|kind| !kind.is_empty()).unwrap_or("other");
    kinds.iter().any(|kind| kind == effective)
}

/// 权限请求未带 kind 时按标题前缀推断（实测 Kimi CLI 的 ACP 全程不发 kind，
/// 标题形如 `Shell: echo hi` / `WriteFile: a.txt` / `StrReplaceFile: b.rs`）。
/// 只认冒号前的首个词，白名单外返回 None（→ other），不做模糊猜测。
pub fn infer_tool_kind_from_title(title: &str) -> Option<&'static str> {
    let head = title
        .split([':', ' ', '`'])
        .next()?
        .trim()
        .to_ascii_lowercase();
    match head.as_str() {
        "shell" | "bash" | "terminal" | "powershell" | "run_terminal_command" => Some("execute"),
        "writefile" | "write" | "strreplacefile" | "edit" | "search_replace" | "apply_patch"
        | "patch" | "notebookedit" => Some("edit"),
        "readfile" | "readmediafile" | "read" | "read_file" => Some("read"),
        "grep" | "glob" | "list_dir" | "search" => Some("search"),
        "fetchurl" | "webfetch" | "web_fetch" | "fetch" | "searchweb" | "websearch" => {
            Some("fetch")
        }
        _ => None,
    }
}

/// 自动放行时选哪个选项。`wildcard`（Automations / 全部放行）= 必须推进：第一
/// 个 allow，没有 allow 就取第一个。按类放行则保守：只在恰好一个 `allow_once`
/// 时选它——Cursor 的 AskQuestion、Codex 的沙箱权限档都是 N 个 allow_once 并列，
/// 那是「让用户选」而不是「同意/拒绝」，自动挑第一个等于替用户乱答。
pub fn pick_auto_approve_option(options: &[Value], wildcard: bool) -> Option<Value> {
    fn kind_of(option: &Value) -> &str {
        option.get("kind").and_then(Value::as_str).unwrap_or("")
    }
    let allow_once: Vec<&Value> = options
        .iter()
        .filter(|option| kind_of(option) == "allow_once")
        .collect();
    let any_allow: Vec<&Value> = options
        .iter()
        .filter(|option| kind_of(option).starts_with("allow"))
        .collect();
    let chosen = if wildcard {
        any_allow.first().copied().or_else(|| options.first())
    } else if allow_once.len() == 1 {
        allow_once.first().copied()
    } else if allow_once.is_empty() && any_allow.len() == 1 {
        any_allow.first().copied()
    } else {
        None
    };
    chosen.and_then(|option| option.get("optionId")).cloned()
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
    /// Our outgoing JSON-RPC requests awaiting a response, keyed by id.
    pending: Mutex<HashMap<u64, oneshot::Sender<PendingResult>>>,
    next_request_id: AtomicU64,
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

impl AcpChatSession {
    async fn snapshot(&self) -> AcpChatSnapshot {
        self.snapshot.read().await.clone()
    }

    async fn write_line(&self, value: &Value) -> AppResult<()> {
        let mut encoded = serde_json::to_vec(value).map_err(|error| {
            AppError::coded(
                "ACP_SERIALIZE_FAILED",
                format!("Unable to encode ACP message: {error}"),
            )
        })?;
        // serde_json escapes newlines inside strings; keep the frame guard so
        // a serializer change can never break the ndjson framing.
        if encoded.contains(&b'\n') || encoded.contains(&b'\r') {
            return Err(AppError::coded(
                "ACP_INVALID_FRAME",
                "ACP message contains an unframed line delimiter",
            ));
        }
        encoded.push(b'\n');
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(&encoded).await.map_err(|error| {
            AppError::coded(
                "ACP_WRITE_FAILED",
                format!("Unable to write to ACP agent: {error}"),
            )
        })?;
        stdin.flush().await.map_err(|error| {
            AppError::coded(
                "ACP_WRITE_FAILED",
                format!("Unable to flush ACP agent input: {error}"),
            )
        })
    }

    /// Send a JSON-RPC request and await its response without a deadline.
    /// Prompt turns are legitimately long-running; callers that need a
    /// deadline wrap this in `tokio::time::timeout`.
    async fn request(&self, method: &str, params: Value) -> AppResult<Value> {
        Self::receive_response(method, self.send_request(method, params).await?).await
    }

    /// Finish writing before releasing turn_control; cancellation must never
    /// reach the adapter ahead of the prompt whose turn it is cancelling.
    async fn send_request(
        &self,
        method: &str,
        params: Value,
    ) -> AppResult<oneshot::Receiver<PendingResult>> {
        let id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().await.insert(id, sender);

        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if let Err(error) = self.write_line(&message).await {
            self.pending.lock().await.remove(&id);
            return Err(error);
        }

        Ok(receiver)
    }

    async fn receive_response(
        method: &str,
        receiver: oneshot::Receiver<PendingResult>,
    ) -> AppResult<Value> {
        match receiver.await {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(rpc_error)) => {
                // ACP 保留错误码：-32000 = auth_required（handshake 据此走 authenticate）。
                let code = match rpc_error.get("code").and_then(Value::as_i64) {
                    Some(JSONRPC_AUTH_REQUIRED) => "ACP_AUTH_REQUIRED",
                    _ => "ACP_AGENT_ERROR",
                };
                Err(AppError::coded(
                    code,
                    format!(
                        "ACP agent rejected '{method}': {}",
                        rpc_error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown error")
                    ),
                ))
            }
            Err(_) => Err(AppError::coded(
                "ACP_PROCESS_EXITED",
                format!("ACP agent exited before responding to '{method}'"),
            )),
        }
    }

    async fn notify(&self, method: &str, params: Value) -> AppResult<()> {
        self.write_line(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
        .await
    }

    async fn respond(&self, id: &Value, result: Result<Value, Value>) -> AppResult<()> {
        let message = match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
        };
        self.write_line(&message).await
    }

    async fn complete_pending_with_error(&self, message: &str) {
        let pending = {
            let mut pending = self.pending.lock().await;
            std::mem::take(&mut *pending)
        };
        for (_, sender) in pending {
            let _ = sender.send(Err(json!({"message": message})));
        }
        self.pending_permissions.clear().await;
        self.pending_elicitations.clear().await;
    }

    /// Answer every outstanding permission request with `cancelled`, as the
    /// spec requires after `session/cancel`.
    async fn cancel_pending_permissions(&self) {
        let errors = self
            .pending_permissions
            .cancel_all(|id| async move {
                let outcome = json!({"outcome": {"outcome": "cancelled"}});
                self.respond(&id, Ok(outcome)).await
            })
            .await;
        for error in errors {
            debug!(chat_id = %self.chat_id, error = %error, "failed to cancel ACP permission request");
        }
    }

    async fn mark_finished(
        &self,
        phase: AcpChatPhase,
        exit_code: Option<i32>,
        error: Option<String>,
    ) -> bool {
        let mut snapshot = self.snapshot.write().await;
        if matches!(snapshot.phase, AcpChatPhase::Exited | AcpChatPhase::Failed) {
            return false;
        }
        snapshot.phase = phase;
        snapshot.exit_code = exit_code;
        snapshot.error = error;
        true
    }

    /// 当前生效的自动放行集合：本回合覆盖优先，否则会话级设置。
    fn effective_auto_approve(&self) -> Vec<String> {
        if let Some(kinds) = self
            .turn_auto_approve
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            return kinds;
        }
        self.auto_approve_kinds
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn set_turn_auto_approve(&self, kinds: Option<Vec<String>>) {
        *self
            .turn_auto_approve
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = kinds;
    }

    async fn set_phase(&self, phase: AcpChatPhase) {
        let mut snapshot = self.snapshot.write().await;
        if matches!(snapshot.phase, AcpChatPhase::Exited | AcpChatPhase::Failed) {
            return;
        }
        snapshot.phase = phase;
    }

    async fn push_stderr_line(&self, line: String) {
        let mut tail = self.stderr_tail.lock().await;
        if tail.len() == STDERR_TAIL_LINES {
            tail.pop_front();
        }
        tail.push_back(line);
    }

    async fn stderr_tail(&self) -> String {
        self.stderr_tail
            .lock()
            .await
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn emit(&self, kind: &str, payload: Value) {
        self.record_event(kind, &payload);
        self.emit_live(kind, payload);
    }

    fn emit_live(&self, kind: &str, payload: Value) {
        let event = AcpChatEvent {
            chat_id: self.chat_id.clone(),
            kind: kind.to_string(),
            payload,
        };
        if !self.event_tap.send(&event) {
            return;
        }
        if let Err(error) = self.app.emit(ACP_CHAT_EVENT, json!(event)) {
            debug!(chat_id = %self.chat_id, error = %error, "ACP chat event emit failed");
        }
    }

    async fn emit_state(&self) {
        let snapshot = self.snapshot().await;
        self.emit(
            "state",
            serde_json::to_value(&snapshot).unwrap_or(Value::Null),
        );
    }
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

impl AcpChatService {
    pub fn new(chats_dir: PathBuf) -> Self {
        Self::with_journal(chats_dir, "runtime-records")
    }

    /// Separate journal owners, shared history and per-conversation locks.
    pub fn new_daemon(chats_dir: PathBuf) -> Self {
        let mut service = Self::with_journal(chats_dir, "runtime-records-daemon");
        service.allow_auth = false;
        service.set_event_log_enabled(true);
        service
    }

    fn with_journal(chats_dir: PathBuf, journal_dir: &str) -> Self {
        let journal = journal::RunJournal::new(chats_dir.join(journal_dir));
        let checkpoints = Arc::new(crate::services::TurnCheckpointService::new(
            chats_dir.parent().unwrap_or(&chats_dir).to_path_buf(),
        ));
        Self {
            allow_auth: true,
            sessions: RwLock::new(HashMap::new()),
            native_sessions: RwLock::new(HashMap::new()),
            lifecycles: std::sync::Mutex::new(HashMap::new()),
            chats_dir,
            turn_notifier: Arc::new(std::sync::RwLock::new(None)),
            sidecar_resource_dir: std::sync::RwLock::new(None),
            journal,
            checkpoints,
            event_tap: EventTap::default(),
            preambles: Arc::new(Preambles::default()),
            hosted_work: std::sync::OnceLock::new(),
        }
    }

    pub fn set_hosted_work(&self, work: crate::services::hosted_work::HostedWork) {
        let _ = self.hosted_work.set(work);
    }

    fn admit_work(&self) -> AppResult<Option<crate::services::hosted_work::WorkTicket>> {
        self.hosted_work.get().map(|work| work.admit()).transpose()
    }

    /// 订阅某个 chat 的事件（与 `acp-chat-event` 同载荷，但不经 webview）。
    /// 无界、按 chat 分发：别的会话再吵、这一轮再长也不丢事件。
    pub fn subscribe_chat(&self, chat_id: &str) -> ChatEventStream {
        self.event_tap.subscribe(chat_id)
    }

    pub(super) fn event_tap(&self) -> EventTap {
        self.event_tap.clone()
    }

    /// 某个权限请求此刻仍在等待时，返回它属于哪个会话实例、哪个 toolCall。
    /// 外部审批（IM 按钮）点按时据此核对，避免批准一个同 key 的新请求。
    pub async fn permission_binding(
        &self,
        chat_id: &str,
        request_key: &str,
    ) -> Option<PermissionBinding> {
        if let Some(session) = self.native_session(chat_id).await {
            return session.permission_binding(request_key).await;
        }
        let session = self.sessions.read().await.get(chat_id.trim()).cloned()?;
        let tool_call_id = session
            .pending_permissions
            .pending_tool_call(request_key)
            .await?;
        Some(PermissionBinding {
            instance_id: session.instance_id.clone(),
            tool_call_id,
        })
    }

    /// 设置（或清除）该 chat 下一条 prompt 的隐藏前言。
    pub fn set_next_prompt_preamble(&self, chat_id: &str, preamble: Option<String>) {
        self.preambles.set(chat_id, preamble);
    }

    fn admission(
        &self,
        chat_id: &str,
        announce: Option<PromptAnnouncement>,
        user: UserPrompt,
    ) -> Admission {
        Admission::new(self.preambles.clone(), chat_id, announce, Some(user))
    }

    async fn lock_chat_lifecycle(&self, chat_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self
                .lifecycles
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            locks.retain(|_, lock| lock.strong_count() > 0);
            let key = chat_id.trim().to_string();
            if let Some(lock) = locks.get(&key).and_then(std::sync::Weak::upgrade) {
                lock
            } else {
                let lock = Arc::new(Mutex::new(()));
                locks.insert(key, Arc::downgrade(&lock));
                lock
            }
        };
        lock.lock_owned().await
    }

    /// 登记侧车资源目录（setup 阶段一次）。未登记时 ctl 解析退回 exe 同目录候选。
    pub fn set_sidecar_resource_dir(&self, dir: PathBuf) {
        if let Ok(mut guard) = self.sidecar_resource_dir.write() {
            *guard = Some(dir);
        }
    }

    /// 本会话可用的 cc-panes-ctl 路径（含逃生阀判定）：CC_PANES_CTL 注入与
    /// http MCP 降级 stdio 共用；解析失败 None，两者同时静默退场。
    fn ctl_env_path(&self) -> Option<String> {
        let dir = self
            .sidecar_resource_dir
            .read()
            .ok()
            .and_then(|guard| guard.clone());
        crate::services::session_ctl_env_value(dir.as_deref(), false)
    }

    /// 注入桌面通知钩子（setup 阶段一次）。Automations 的 headless 会话
    /// （chatId 以 `auto-` 开头）不打扰——结果进运行历史。
    pub fn set_turn_notifier(&self, notifier: AcpTurnNotifier) {
        *self
            .turn_notifier
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(notifier);
    }

    /// Spawn the adapter, run the `initialize` + `session/new` handshake and
    /// return the ready snapshot. On any failure the child is torn down.
    pub async fn start(
        &self,
        app: Arc<dyn EventEmitter>,
        chat_id: String,
        spec: AcpLaunchSpec,
    ) -> AppResult<AcpChatSnapshot> {
        if !self.allow_auth && crate::services::acp_engine::desktop_required(&spec.engine_id) {
            return Err(AppError::coded(
                "ACP_DESKTOP_REQUIRED",
                "This engine requires the desktop launch environment",
            ));
        }
        self.start_resolved(app, chat_id, spec, None).await
    }

    // Only the normal guarded entry point and the sealed, local preparation
    // path below may start a process. Both retain the same daemon auth policy.
    async fn start_resolved(
        &self,
        app: Arc<dyn EventEmitter>,
        chat_id: String,
        spec: AcpLaunchSpec,
        prepared: Option<prepared::Grant>,
    ) -> AppResult<AcpChatSnapshot> {
        // Every start (guarded or prepared) counts as hosted work through the
        // handshake, and is refused once an idle shutdown has begun.
        let _work = self.admit_work()?;
        let chat_id_trimmed = chat_id.trim();
        if chat_id_trimmed.is_empty() {
            return Err(AppError::coded(
                "ACP_CHAT_ID_REQUIRED",
                "ACP chat id cannot be empty",
            ));
        }
        // portable-pty style silent-HOME-fallback bug class: validate cwd
        // before spawning so the agent never runs in the wrong repository.
        let cwd = Path::new(&spec.cwd);
        if spec.remote.is_none() && !cwd.is_dir() {
            return Err(AppError::coded_with_params(
                "ACP_CWD_INVALID",
                format!(
                    "ACP chat cwd does not exist or is not a directory: {}",
                    spec.cwd
                ),
                HashMap::from([("cwd".to_string(), spec.cwd.clone())]),
            ));
        }
        let _lifecycle = self.lock_chat_lifecycle(&chat_id).await;
        if !self.allow_auth
            && self
                .snapshot(chat_id_trimmed)
                .await
                .is_some_and(|snapshot| {
                    !matches!(snapshot.phase, AcpChatPhase::Exited | AcpChatPhase::Failed)
                })
        {
            return Err(AppError::coded(
                "ACP_CHAT_OWNED",
                "This daemon chat is already active. Attach or stop it before restarting.",
            ));
        }
        if spec.engine_id == native::ENGINE && spec.remote.is_some() {
            return Err(AppError::coded(
                "ACP_REMOTE_UNSUPPORTED",
                "The built-in engine runs on this computer only; pick another engine for a remote device",
            ));
        }
        if spec.engine_id == native::ENGINE {
            return self.start_native(app, chat_id_trimmed, spec).await;
        }
        if self
            .native_sessions
            .read()
            .await
            .contains_key(chat_id_trimmed)
        {
            self.stop_locked(chat_id_trimmed).await?;
        }
        if self.sessions.read().await.contains_key(chat_id_trimmed) {
            // Replace semantics keep the tab as the single owner of one live
            // conversation: restarting a chat stops the previous process.
            self.stop_locked(chat_id_trimmed).await?;
        }

        let owner = Ownership::acquire(&self.chats_dir, chat_id_trimmed, &spec)?;
        let mut command = no_window_tokio_command(&spec.command);
        // 远端会话的 cwd 在对方机器上；本机 ssh 进程放在家目录跑即可。
        let local_cwd = match &spec.remote {
            Some(_) => dirs::home_dir().unwrap_or_else(std::env::temp_dir),
            None => cwd.to_path_buf(),
        };
        command
            .args(&spec.args)
            .current_dir(&local_cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // A CC-Panes dev instance may itself run under a Claude session; these
        // block or reshape nested CLI startup.
        command.env_remove("CLAUDECODE");
        command.env_remove("CLAUDE_CODE_ENTRYPOINT");
        for key in &spec.env_remove {
            command.env_remove(key);
        }
        command.envs(spec.env.iter().map(|(key, value)| (key, value)));
        // 与 PTY 终端同一条控制通道：ctl 可解析就注入 CC_PANES_CTL，agent 即使
        // 不会 MCP 也能经 CLI 触达 cc-panes；与下面的 stdio MCP 降级共用逃生阀
        // CCPANES_SESSION_CTL_ENV（关掉则两者同时消失）。解析失败静默跳过——
        // 控制通道缺失绝不该阻断会话启动。
        let ctl_path = spec.remote.is_none().then(|| self.ctl_env_path()).flatten();
        if let Some(ctl) = &ctl_path {
            command.env(crate::services::SESSION_CTL_ENV_KEY, ctl);
        }
        process_guard::configure_command(command.as_std_mut());

        // Resolution and the lifecycle lock may both have taken time.
        if let Some(grant) = &prepared {
            grant.check().await?;
        }
        let mut child = command.spawn().map_err(|error| {
            AppError::coded(
                "ACP_SPAWN_FAILED",
                format!("Unable to start ACP agent '{}': {error}", spec.engine_id),
            )
        })?;
        let guard = match attach_guard(&child) {
            Ok(guard) => guard,
            Err(error) => {
                // Fail closed like web-access: an unguarded adapter could
                // outlive the app together with the CLI tree it spawned.
                let _ = child.kill().await;
                return Err(error);
            }
        };
        let stdin = child.stdin.take().ok_or_else(|| {
            AppError::coded("ACP_SPAWN_FAILED", "ACP agent stdin was not captured")
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            AppError::coded("ACP_SPAWN_FAILED", "ACP agent stdout was not captured")
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            AppError::coded("ACP_SPAWN_FAILED", "ACP agent stderr was not captured")
        })?;

        let session = Arc::new(AcpChatSession {
            prepared,
            allow_auth: self.allow_auth,
            owner: parking_lot::Mutex::new(Some(owner)),
            chat_id: chat_id_trimmed.to_string(),
            app,
            snapshot: RwLock::new(AcpChatSnapshot {
                chat_id: chat_id_trimmed.to_string(),
                engine_id: spec.engine_id.clone(),
                phase: AcpChatPhase::Starting,
                acp_session_id: None,
                codex_thread_id: None,
                agent_capabilities: None,
                protocol_version: None,
                modes: None,
                models: None,
                config_options: None,
                auto_approve_kinds: spec.auto_approve_kinds.clone(),
                exit_code: None,
                error: None,
                launch_profile_id: spec.launch_profile_id.clone(),
                transport_fallback: spec.transport_fallback.clone(),
            }),
            stdin: Mutex::new(stdin),
            process: AcpProcess::new(child, guard),
            turn_control: Mutex::new(()),
            pending: Mutex::new(HashMap::new()),
            next_request_id: AtomicU64::new(1),
            pending_permissions: PendingPermissions::default(),
            pending_elicitations: elicitation::PendingElicitations::default(),
            stderr_tail: Mutex::new(VecDeque::new()),
            auto_approve_kinds: std::sync::RwLock::new(spec.auto_approve_kinds.clone()),
            turn_auto_approve: std::sync::Mutex::new(None),
            tool_kinds: std::sync::Mutex::new(HashMap::new()),
            edits: std::sync::Mutex::new(edits::ObservedEdits::default()),
            chats_dir: self.chats_dir.clone(),
            turn_notifier: self.turn_notifier.clone(),
            terminals: Arc::new(super::acp_client_ops::AcpTerminalManager::default()),
            cwd: cwd.to_path_buf(),
            remote: spec.remote.is_some(),
            journal: self.journal.clone(),
            checkpoints: self.checkpoints.clone(),
            active_run: std::sync::Mutex::new(None),
            client_writes: Arc::new(RwLock::new(())),
            event_tap: self.event_tap.clone(),
            instance_id: uuid::Uuid::new_v4().to_string(),
        });
        self.sessions
            .write()
            .await
            .insert(chat_id_trimmed.to_string(), session.clone());

        tokio::spawn(read_stdout(session.clone(), stdout));
        tokio::spawn(read_stderr(session.clone(), stderr));
        session.emit_state().await;

        match self.handshake(&session, &spec).await {
            Ok(snapshot) => Ok(snapshot),
            Err(error)
                if !self.allow_auth
                    && crate::services::acp_engine::desktop_required(&spec.engine_id) =>
            {
                // Never surface adapter stderr or an interactive sign-in link to
                // a mobile caller when local preparation proves insufficient.
                let failure =
                    if is_auth_required(&error) || error.code() == Some("ACP_DESKTOP_REQUIRED") {
                        prepared::desktop_required()
                    } else {
                        AppError::coded("ACP_HANDSHAKE_FAILED", "Local adapter handshake failed")
                    };
                self.teardown(&session, AcpChatPhase::Failed, Some(failure.to_string()))
                    .await;
                Err(failure)
            }
            Err(error) => {
                warn!(chat_id = %chat_id_trimmed, engine = %spec.engine_id, error = %error, "ACP handshake failed");
                let stderr_tail = session.stderr_tail().await;
                let detail = if stderr_tail.trim().is_empty() {
                    error.to_string()
                } else {
                    format!("{error}\n{stderr_tail}")
                };
                self.teardown(&session, AcpChatPhase::Failed, Some(detail.clone()))
                    .await;
                Err(AppError::coded("ACP_HANDSHAKE_FAILED", detail))
            }
        }
    }

    async fn handshake(
        &self,
        session: &Arc<AcpChatSession>,
        spec: &AcpLaunchSpec,
    ) -> AppResult<AcpChatSnapshot> {
        let cwd = spec.cwd.as_str();
        let initialize = tokio::time::timeout(
            HANDSHAKE_TIMEOUT,
            session.request(
                "initialize",
                json!({
                    "protocolVersion": ACP_PROTOCOL_VERSION,
                    // 客户端能力（acp_client_ops.rs 兑现）：agent 经我们读写文件、跑
                    // 命令，工具卡才能拿到实时终端输出与 diff 前后文。
                    // 远端会话不声明：这些请求会落到本机文件系统上，路径却是对方机器的。
                    "clientCapabilities": {
                        "fs": {"readTextFile": !session.remote, "writeTextFile": !session.remote},
                        "terminal": !session.remote,
                        "elicitation": {"form": {}},
                        // claude-agent-acp 的扩展能力：转发子 agent 的正文/思维链（条目
                        // 带 `_meta.claudeCode.parentToolUseId`），不声明则适配器一律剥掉，
                        // 前端只能看到 Task 卡和它的最终汇报。
                        "_meta": {"subagent-transcript": true},
                    },
                }),
            ),
        )
        .await
        .map_err(|_| AppError::coded("ACP_HANDSHAKE_TIMEOUT", "ACP initialize timed out"))??;

        let capabilities = initialize.get("agentCapabilities").cloned();
        {
            let mut snapshot = session.snapshot.write().await;
            snapshot.agent_capabilities = capabilities.clone();
            snapshot.protocol_version = initialize.get("protocolVersion").and_then(Value::as_u64);
        }
        let capability = |path: &[&str]| -> bool {
            let mut node = capabilities.as_ref();
            for key in path {
                node = node.and_then(|value| value.get(key));
            }
            node.and_then(Value::as_bool).unwrap_or(false)
        };

        // http 形态的 MCP 服务器要求 agent 广告 mcpCapabilities.http；不广告的
        // 引擎不再静默丢弃——降级成 stdio 形态（cc-panes-ctl mcp-proxy，stdio 是
        // ACP 基线能力），ctl 解析不到才退回旧的丢弃行为。
        let ctl_path = self.ctl_env_path();
        let mcp_servers: Vec<Value> = spec
            .mcp_servers
            .iter()
            .filter_map(|server| match server.get("type").and_then(Value::as_str) {
                Some("http") => {
                    if capability(&["mcpCapabilities", "http"]) {
                        Some(server.clone())
                    } else {
                        http_to_stdio_fallback(server, ctl_path.as_deref())
                    }
                }
                Some("sse") => capability(&["mcpCapabilities", "sse"]).then(|| server.clone()),
                // stdio 是基线能力
                _ => Some(server.clone()),
            })
            .collect();

        // 优先续接：agent 广告 loadSession 且调用方带了会话 id。失败则降级
        // 新会话（旧会话可能已被 agent 侧清理），降级必须对用户可见。
        let mut resumed_session_id: Option<String> = None;
        let mut session_response: Option<Value> = None;
        // 降级成新会话时记下原会话 id：本地转写据此以只读前缀恢复（§8）。
        let mut fallback_from: Option<String> = None;
        // loadSession 成功：协议回放只有本会话正文，继承段（更早会话/换引擎交接）另推。
        let mut loaded = false;
        // session/resume 成功：上下文接回，但协议侧没有回放，旧正文靠本地转写。
        let mut resumed_without_replay = false;
        if let Some(source) = spec.fork_acp_session_id.as_deref() {
            let (child, response) =
                fork::fork_session(session, source, capabilities.as_ref(), cwd, &mcp_servers)
                    .await?;
            resumed_session_id = Some(child);
            session_response = Some(response);
        } else if let Some(resume_id) = spec
            .resume_acp_session_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            if capability(&["loadSession"]) {
                let load = auth::retry(session, &initialize, || {
                    replay::load(
                        |phase| {
                            session.emit(
                                "history_replay",
                                json!({
                                    "phase": phase, "acpSessionId": resume_id,
                                }),
                            )
                        },
                        async {
                            tokio::time::timeout(
                                HANDSHAKE_TIMEOUT,
                                session.request(
                                    "session/load",
                                    json!({
                                        "sessionId": resume_id,
                                        "cwd": cwd,
                                        "mcpServers": mcp_servers,
                                    }),
                                ),
                            )
                            .await
                            .map_err(|_| {
                                AppError::coded(
                                    "ACP_HANDSHAKE_TIMEOUT",
                                    "ACP session/load timed out",
                                )
                            })?
                        },
                    )
                })
                .await;
                match load {
                    Ok(response) => {
                        resumed_session_id = Some(resume_id.to_string());
                        session_response = Some(response);
                        loaded = true;
                    }
                    Err(error)
                        if error.code() == Some("ACP_HANDSHAKE_TIMEOUT")
                            || is_auth_required(&error) =>
                    {
                        return Err(error);
                    }
                    Err(error) => {
                        warn!(chat_id = %session.chat_id, error = %error, "ACP session/load failed; starting a fresh session");
                        fallback_from = Some(resume_id.to_string());
                        session.emit(
                            "notification",
                            json!({
                                "method": "ccpanes/load-failed",
                                "params": {"error": error.to_string()},
                            }),
                        );
                    }
                }
            } else if supports_session_resume(capabilities.as_ref()) {
                // 不广告 loadSession、但广告 `sessionCapabilities.resume`（如 DeepSeek
                // Harness）：`session/resume` 让 agent 接回原会话上下文，只是不回放历史。
                // 画面上的旧消息由本地转写补（同 id，见 transcript::resume_restore）。
                let resume = auth::retry(session, &initialize, || async {
                    tokio::time::timeout(
                        HANDSHAKE_TIMEOUT,
                        session.request(
                            "session/resume",
                            json!({
                                "sessionId": resume_id,
                                "cwd": cwd,
                                "mcpServers": mcp_servers,
                            }),
                        ),
                    )
                    .await
                    .map_err(|_| {
                        AppError::coded("ACP_HANDSHAKE_TIMEOUT", "ACP session/resume timed out")
                    })?
                })
                .await;
                match resume {
                    Ok(response) => {
                        resumed_session_id = Some(resume_id.to_string());
                        session_response = Some(response);
                        resumed_without_replay = true;
                    }
                    Err(error)
                        if error.code() == Some("ACP_HANDSHAKE_TIMEOUT")
                            || is_auth_required(&error) =>
                    {
                        return Err(error);
                    }
                    Err(error) => {
                        warn!(chat_id = %session.chat_id, error = %error, "ACP session/resume failed; starting a fresh session");
                        fallback_from = Some(resume_id.to_string());
                        session.emit(
                            "notification",
                            json!({
                                "method": "ccpanes/load-failed",
                                "params": {"error": error.to_string()},
                            }),
                        );
                    }
                }
            } else {
                fallback_from = Some(resume_id.to_string());
                session.emit(
                    "notification",
                    json!({
                        "method": "ccpanes/load-unsupported",
                        "params": {"engineId": spec.engine_id},
                    }),
                );
            }
        }

        let (acp_session_id, response) =
            if let (Some(id), Some(response)) = (resumed_session_id, session_response) {
                (id, response)
            } else {
                let new_session_params = json!({"cwd": cwd, "mcpServers": mcp_servers});
                let new_session = auth::retry(session, &initialize, || async {
                    tokio::time::timeout(
                        HANDSHAKE_TIMEOUT,
                        session.request("session/new", new_session_params.clone()),
                    )
                    .await
                    .map_err(|_| {
                        AppError::coded("ACP_HANDSHAKE_TIMEOUT", "ACP session/new timed out")
                    })?
                })
                .await?;
                let id = new_session
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .map(str::to_string)
                    .ok_or_else(|| {
                        AppError::coded(
                            "ACP_HANDSHAKE_FAILED",
                            "ACP session/new returned no sessionId",
                        )
                    })?;
                (id, new_session)
            };

        if let Some(grant) = &session.prepared {
            prepared::check_initial_mode(&response)?;
            grant.check().await?;
        }
        {
            let mut snapshot = session.snapshot.write().await;
            session
                .owner
                .lock()
                .as_mut()
                .ok_or_else(|| AppError::from("Chat ended during handshake"))?
                .bind(&self.chats_dir, &acp_session_id)?;
            snapshot.acp_session_id = Some(acp_session_id.clone());
            snapshot.modes = response.get("modes").filter(|v| !v.is_null()).cloned();
            snapshot.models = response.get("models").filter(|v| !v.is_null()).cloned();
            snapshot.config_options = response
                .get("configOptions")
                .filter(|v| v.is_array())
                .cloned()
                .map(normalize_config_options);
            snapshot.phase = AcpChatPhase::Ready;
        }
        self.write_chat_meta(&acp_session_id, &spec.engine_id, cwd, None);
        if let Some(from) = fallback_from.as_deref() {
            // 先于 ready 状态推送：前端据此把旧转写放进只读前缀而非新会话正文。
            // 不进运行日志（emit_live）——这是本地回显，不是 agent 产出。
            if let Some(payload) = transcript::inherit(&self.chats_dir, from, &acp_session_id) {
                session.emit_live("transcript_restore", payload);
            }
        } else if loaded {
            if let Some(payload) = transcript::inherited_restore(&self.chats_dir, &acp_session_id) {
                session.emit_live("transcript_restore", payload);
            }
        } else if resumed_without_replay {
            if let Some(payload) = transcript::resume_restore(&self.chats_dir, &acp_session_id) {
                session.emit_live("transcript_restore", payload);
            }
        }
        session.emit_state().await;
        Ok(session.snapshot().await)
    }

    /// Submit a prompt as ACP ContentBlock array (text / image / resource_link).
    /// Returns immediately; the turn streams through `session/update` events
    /// and finishes with a `turn_ended` event.
    pub async fn prompt(self: &Arc<Self>, chat_id: &str, blocks: Vec<Value>) -> AppResult<()> {
        self.prompt_from(chat_id, blocks, UserPrompt::desktop())
            .await
    }

    /// 同 `prompt`，但带上 prompt 的身份与来源（进 `user_prompt` 事件）。
    pub async fn prompt_from(
        self: &Arc<Self>,
        chat_id: &str,
        blocks: Vec<Value>,
        user: UserPrompt,
    ) -> AppResult<()> {
        let work = self.admit_work()?;
        let admission = self.admission(chat_id, None, user);
        if let Some(session) = self.native_session(chat_id).await {
            if let (Some(id), Some(text)) = (
                session.snapshot().await.acp_session_id,
                blocks
                    .iter()
                    .filter_map(|block| block["text"].as_str())
                    .find(|text| !handoff::is_handoff_context(text)),
            ) {
                self.note_chat_title(&id, text);
            }
            let (ack, accepted) = oneshot::channel();
            tokio::spawn(async move {
                let _work = work;
                match session.admit(blocks, admission).await {
                    Ok(done) => {
                        let _ = ack.send(Ok(()));
                        let _ = done.await;
                    }
                    Err(error) => {
                        let _ = ack.send(Err(error));
                    }
                }
            });
            return accepted
                .await
                .map_err(|error| AppError::from(error.to_string()))?;
        }
        let service = self.clone();
        let session = self.session(chat_id).await?;
        let (ack, accepted) = oneshot::channel();
        tokio::spawn(async move {
            let _work = work;
            match service.prepare_turn(session, blocks, admission).await {
                Ok((session, response)) => {
                    let _ = ack.send(Ok(()));
                    let _ = run_turn(&session, response).await;
                }
                Err(error) => {
                    let _ = ack.send(Err(error));
                }
            }
        });
        accepted
            .await
            .map_err(|error| AppError::from(error.to_string()))?
    }

    /// Dropping a timeout waiter must not abandon admission or durable finalization.
    pub async fn prompt_and_wait(
        self: &Arc<Self>,
        chat_id: &str,
        blocks: Vec<Value>,
    ) -> AppResult<String> {
        self.prompt_and_wait_from(chat_id, blocks, None, UserPrompt::desktop())
            .await
    }

    /// 同 `prompt_and_wait`，但「检查就绪 → 占回合 → 广播公告」是一个原子动作：
    /// 回合进行中（例如界面里刚发了一条）直接拒绝 `ACP_TURN_IN_PROGRESS`，
    /// 不会先广播再失败。外部提交（Bot / IM）走这里。
    pub async fn prompt_and_wait_announced(
        self: &Arc<Self>,
        chat_id: &str,
        blocks: Vec<Value>,
        announce: Option<PromptAnnouncement>,
    ) -> AppResult<String> {
        self.prompt_and_wait_from(chat_id, blocks, announce, UserPrompt::desktop())
            .await
    }

    /// 同 `prompt_and_wait_announced`，并指明 prompt 身份与来源（Bot / IM 外部提交）。
    pub async fn prompt_and_wait_from(
        self: &Arc<Self>,
        chat_id: &str,
        blocks: Vec<Value>,
        announce: Option<PromptAnnouncement>,
        user: UserPrompt,
    ) -> AppResult<String> {
        self.prompt_and_wait_with(chat_id, blocks, announce, user, None)
            .await
    }

    /// 同 `prompt_and_wait_from`，并给**本回合**一个自动放行集合（Bot 组网远程策略）：
    /// 只罩住被接纳的这一回合，随回合结束失效，会话级设置不动。
    pub async fn prompt_and_wait_with(
        self: &Arc<Self>,
        chat_id: &str,
        blocks: Vec<Value>,
        announce: Option<PromptAnnouncement>,
        user: UserPrompt,
        auto_approve_override: Option<Vec<String>>,
    ) -> AppResult<String> {
        let work = self.admit_work()?;
        let admission = self
            .admission(chat_id, announce, user)
            .with_auto_approve_override(auto_approve_override);
        if let Some(session) = self.native_session(chat_id).await {
            return tokio::spawn(async move {
                let _work = work;
                session
                    .admit(blocks, admission)
                    .await?
                    .await
                    .map_err(|error| AppError::from(error.to_string()))?
            })
            .await
            .map_err(|error| AppError::from(error.to_string()))?;
        }
        let service = self.clone();
        let session = self.session(chat_id).await?;
        tokio::spawn(async move {
            let _work = work;
            let (session, response) = service.prepare_turn(session, blocks, admission).await?;
            run_turn(&session, response).await
        })
        .await
        .map_err(|error| AppError::from(error.to_string()))?
    }

    /// Cancel the in-flight turn. The agent responds to the outstanding
    /// `session/prompt` with `cancelled`, which ends the turn on our side.
    pub async fn cancel(&self, chat_id: &str) -> AppResult<()> {
        if let Some(session) = self.native_session(chat_id).await {
            return session.cancel().await;
        }
        let session = self.session(chat_id).await?;
        let _turn = session.turn_control.lock().await;
        if session.snapshot.read().await.phase != AcpChatPhase::Generating {
            return Ok(());
        }
        let acp_session_id = session
            .snapshot
            .read()
            .await
            .acp_session_id
            .clone()
            .ok_or_else(|| {
                AppError::coded(
                    "ACP_SESSION_NOT_READY",
                    "ACP session has not finished starting",
                )
            })?;
        session.cancel_pending_permissions().await;
        session.mark_run_cancel_requested();
        elicitation::cancel_all(&session).await;
        session
            .notify("session/cancel", json!({"sessionId": acp_session_id}))
            .await
    }

    /// Switch the session mode (approval behavior / plan mode / …).
    /// The mode id must come from `modes.availableModes` advertised by the agent.
    pub async fn set_mode(&self, chat_id: &str, mode_id: String) -> AppResult<()> {
        if let Some(session) = self.native_session(chat_id).await {
            return session.set_option("mode", json!(mode_id)).await;
        }
        let session = self.session(chat_id).await?;
        prepared::check_policy_change(&session).await?;
        let acp_session_id = session
            .snapshot
            .read()
            .await
            .acp_session_id
            .clone()
            .ok_or_else(|| {
                AppError::coded(
                    "ACP_SESSION_NOT_READY",
                    "ACP session has not finished starting",
                )
            })?;
        session
            .request(
                "session/set_mode",
                json!({"sessionId": acp_session_id, "modeId": mode_id}),
            )
            .await?;
        {
            let mut snapshot = session.snapshot.write().await;
            if let Some(modes) = snapshot.modes.as_mut() {
                modes["currentModeId"] = json!(mode_id);
            }
            mirror_into_config_options(&mut snapshot, "mode", &json!(mode_id));
        }
        session.emit_state().await;
        Ok(())
    }

    /// Switch the model. Only available when the agent advertised `models`.
    pub async fn set_model(&self, chat_id: &str, model_id: String) -> AppResult<()> {
        if let Some(session) = self.native_session(chat_id).await {
            return session.set_option("model", json!(model_id)).await;
        }
        let session = self.session(chat_id).await?;
        let acp_session_id = session
            .snapshot
            .read()
            .await
            .acp_session_id
            .clone()
            .ok_or_else(|| {
                AppError::coded(
                    "ACP_SESSION_NOT_READY",
                    "ACP session has not finished starting",
                )
            })?;
        session
            .request(
                "session/set_model",
                json!({"sessionId": acp_session_id, "modelId": model_id}),
            )
            .await?;
        {
            let mut snapshot = session.snapshot.write().await;
            if let Some(models) = snapshot.models.as_mut() {
                models["currentModelId"] = json!(model_id);
            }
            mirror_into_config_options(&mut snapshot, "model", &json!(model_id));
        }
        session.emit_state().await;
        Ok(())
    }

    /// Set one session config option (`session/set_config_option`). `config_id`
    /// must come from `configOptions` advertised by the agent. The response carries
    /// the full refreshed list, which becomes the new snapshot state — some
    /// adapters (claude-agent-acp #714) do not follow up with a
    /// `config_option_update`, so the response is the only reliable sync point.
    pub async fn set_config_option(
        &self,
        chat_id: &str,
        config_id: String,
        value: Value,
    ) -> AppResult<()> {
        if let Some(session) = self.native_session(chat_id).await {
            return session.set_option(&config_id, value).await;
        }
        let session = self.session(chat_id).await?;
        prepared::check_policy_change(&session).await?;
        let acp_session_id = session
            .snapshot
            .read()
            .await
            .acp_session_id
            .clone()
            .ok_or_else(|| {
                AppError::coded(
                    "ACP_SESSION_NOT_READY",
                    "ACP session has not finished starting",
                )
            })?;
        let response = session
            .request(
                "session/set_config_option",
                json!({
                    "sessionId": acp_session_id,
                    "configId": config_id,
                    "value": value,
                }),
            )
            .await?;
        {
            let mut snapshot = session.snapshot.write().await;
            match response.get("configOptions").filter(|v| v.is_array()) {
                Some(options) => {
                    apply_config_options(&mut snapshot, options.clone());
                }
                None => {
                    // 没回全表：至少把我们设的值写进去，保证选择器不回弹。
                    if let Some(Value::Array(options)) = snapshot.config_options.as_mut() {
                        for option in options.iter_mut() {
                            if config_option_id(option) == Some(config_id.as_str()) {
                                option["currentValue"] = value.clone();
                            }
                        }
                    }
                }
            }
        }
        session.emit_state().await;
        Ok(())
    }

    /// 会话中改自动放行策略（立即对后续 `session/request_permission` 生效；
    /// 已弹出的审批卡不回收，仍由用户回答）。
    pub async fn set_auto_approve(&self, chat_id: &str, kinds: Vec<String>) -> AppResult<()> {
        if let Some(session) = self.native_session(chat_id).await {
            return session.set_auto_approve(kinds).await;
        }
        let session = self.session(chat_id).await?;
        if !kinds.is_empty() {
            prepared::check_policy_change(&session).await?;
        }
        let kinds: Vec<String> = kinds
            .into_iter()
            .map(|kind| kind.trim().to_string())
            .filter(|kind| !kind.is_empty())
            .collect();
        *session
            .auto_approve_kinds
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = kinds.clone();
        session.snapshot.write().await.auto_approve_kinds = kinds;
        session.emit_state().await;
        Ok(())
    }

    /// Relay the user's decision for a `session/request_permission` request.
    pub async fn respond_permission(
        &self,
        chat_id: &str,
        request_key: String,
        option_id: Option<String>,
    ) -> AppResult<()> {
        self.respond_permission_by(chat_id, request_key, option_id, "desktop")
            .await
    }

    /// 同 `respond_permission`，`by` 标明是哪一端处理的（进 `permission_resolved`）。
    pub async fn respond_permission_by(
        &self,
        chat_id: &str,
        request_key: String,
        option_id: Option<String>,
        by: &str,
    ) -> AppResult<()> {
        if let Some(session) = self.native_session(chat_id).await {
            return session.respond_permission(request_key, option_id, by).await;
        }
        let chosen = option_id.clone();
        let session = self.session(chat_id).await?;
        let outcome = match option_id {
            Some(option_id) => json!({"outcome": {"outcome": "selected", "optionId": option_id}}),
            None => json!({"outcome": {"outcome": "cancelled"}}),
        };
        let session_ref = &session;
        let recorded_key = request_key.clone();
        session
            .pending_permissions
            .respond(&request_key, |id, cancelling| async move {
                let outcome = if cancelling {
                    json!({"outcome": {"outcome": "cancelled"}})
                } else {
                    outcome
                };
                session_ref.respond(&id, Ok(outcome.clone())).await?;
                // 实时也发：在 IM 里批准时桌面卡片要消失，反之 IM 按钮要撤下。
                let option_id = if cancelling { None } else { chosen };
                session_ref.emit(
                    "permission_resolved",
                    json!({"requestKey":recorded_key,"optionId":option_id,"by":by,"result":outcome}),
                );
                Ok(())
            })
            .await
    }

    pub async fn snapshot(&self, chat_id: &str) -> Option<AcpChatSnapshot> {
        if let Some(session) = self.native_session(chat_id).await {
            return Some(session.snapshot().await);
        }
        let session = self.sessions.read().await.get(chat_id.trim()).cloned()?;
        Some(session.snapshot().await)
    }

    /// 正在生成回复的对话数（保持唤醒的 ACP 活动源）。
    pub async fn generating_count(&self) -> usize {
        let acp: Vec<_> = self.sessions.read().await.values().cloned().collect();
        let native: Vec<_> = self
            .native_sessions
            .read()
            .await
            .values()
            .cloned()
            .collect();
        let mut count = 0;
        for session in &acp {
            if session.snapshot.read().await.phase == AcpChatPhase::Generating {
                count += 1;
            }
        }
        for session in &native {
            if session.snapshot().await.phase == AcpChatPhase::Generating {
                count += 1;
            }
        }
        count
    }

    /// Stop the adapter process and forget the chat. Used by tab close and by
    /// explicit conversation restarts.
    pub async fn stop(&self, chat_id: &str) -> AppResult<()> {
        let _lifecycle = self.lock_chat_lifecycle(chat_id).await;
        self.stop_locked(chat_id).await
    }

    async fn stop_locked(&self, chat_id: &str) -> AppResult<()> {
        let native = self.native_sessions.write().await.remove(chat_id.trim());
        if let Some(session) = native {
            session.stop(None).await?;
        }
        let session = {
            let mut sessions = self.sessions.write().await;
            sessions.remove(chat_id.trim())
        };
        let Some(session) = session else {
            return Ok(());
        };
        self.teardown(&session, AcpChatPhase::Exited, None).await;
        Ok(())
    }

    async fn teardown(
        &self,
        session: &Arc<AcpChatSession>,
        phase: AcpChatPhase,
        error: Option<String>,
    ) {
        session.mark_run_interrupted();
        // agent 开的终端子进程不能比会话活得长。
        session.terminals.release_all().await;
        let exit_code = session
            .process
            .kill()
            .await
            .ok()
            .and_then(|status| status.code());
        if session.mark_finished(phase, exit_code, error).await {
            session.emit_state().await;
        }
        session
            .complete_pending_with_error("ACP chat session was stopped")
            .await;
        {
            let _turn = session.turn_control.lock().await;
            session.finish_recorded_turn("interrupted").await;
        }
        session.owner.lock().take();
        // Drop the map entry if it still points at this session (start() may
        // have already replaced it).
        let mut sessions = self.sessions.write().await;
        if sessions
            .get(&session.chat_id)
            .is_some_and(|existing| Arc::ptr_eq(existing, session))
        {
            sessions.remove(&session.chat_id);
        }
    }

    /// Stop every adapter during application shutdown.
    pub async fn cleanup_all(&self) {
        let native_ids = self
            .native_sessions
            .read()
            .await
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for id in native_ids {
            if let Err(error) = self.stop(&id).await {
                tracing::warn!(%error,"Failed to stop native Codex session");
            }
        }
        let chat_ids = self
            .sessions
            .read()
            .await
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for chat_id in chat_ids {
            if let Err(error) = self.stop(&chat_id).await {
                warn!(chat_id = %chat_id, error = %error, "failed to stop ACP chat during cleanup");
            }
        }
        if let Err(error) = self.journal.shutdown().await {
            tracing::error!(%error, "Agent journal shutdown failed");
        }
    }

    /// 正在运行的对话当前的历史标题（用户改名 / agent 起的 / 首条 prompt 截取）。
    /// 派发归属用它给「由哪个对话派发」起名；对话不在或还没标题时为 None。
    pub async fn chat_title(&self, chat_id: &str) -> Option<String> {
        let acp_session_id = self.snapshot(chat_id).await?.acp_session_id?;
        let meta = read_meta(&self.meta_path(&acp_session_id)?)?;
        meta.get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_string)
    }

    // ---- 会话历史元数据（按 acpSessionId 落盘） ----

    fn meta_path(&self, acp_session_id: &str) -> Option<PathBuf> {
        meta_path_in(&self.chats_dir, acp_session_id)
    }

    fn write_chat_meta(
        &self,
        acp_session_id: &str,
        engine_id: &str,
        cwd: &str,
        title: Option<&str>,
    ) {
        let Some(path) = self.meta_path(acp_session_id) else {
            return;
        };
        let now = unix_millis();
        // Resume refreshes identity/timestamps, while preserving user title
        // ownership and other metadata written by newer versions of the app.
        let mut meta = read_meta(&path)
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        let created_at = meta.get("createdAt").and_then(Value::as_i64).unwrap_or(now);
        let kept_title = title
            .map(str::to_string)
            .or_else(|| {
                meta.get("title")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_default();
        meta["acpSessionId"] = json!(acp_session_id);
        meta["engineId"] = json!(engine_id);
        handoff::note_engine(&mut meta, engine_id);
        meta["cwd"] = json!(cwd);
        meta["title"] = json!(kept_title);
        meta["createdAt"] = json!(created_at);
        meta["updatedAt"] = json!(now);
        if std::fs::create_dir_all(&self.chats_dir).is_ok() {
            if let Err(error) = std::fs::write(&path, meta.to_string()) {
                warn!(error = %error, "failed to write ACP chat meta");
            }
        }
    }

    fn note_chat_title(&self, acp_session_id: &str, text: &str) {
        let Some(path) = self.meta_path(acp_session_id) else {
            return;
        };
        let Some(mut meta) = read_meta(&path) else {
            return;
        };
        let has_title = meta
            .get("title")
            .and_then(Value::as_str)
            .is_some_and(|title| !title.trim().is_empty());
        if !has_title {
            // 压掉换行/连续空白再截断，避免多行 prompt 的首行断句难读。
            let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let title: String = cleaned.chars().take(60).collect();
            meta["title"] = json!(title);
            meta["titleSource"] = json!(TITLE_SOURCE_AUTO);
        }
        meta["updatedAt"] = json!(unix_millis());
        if let Err(error) = std::fs::write(&path, meta.to_string()) {
            warn!(error = %error, "failed to update ACP chat meta");
        }
    }

    /// 重命名历史会话（写 meta 的 title；空标题恢复自动抓取行为）。
    pub fn rename_chat_history(&self, acp_session_id: &str, title: &str) -> AppResult<()> {
        let path = self
            .meta_path(acp_session_id)
            .ok_or_else(|| AppError::coded("ACP_BAD_SESSION_ID", "ACP session id is invalid"))?;
        let raw = std::fs::read_to_string(&path)
            .map_err(|error| AppError::from(format!("Unable to read ACP chat meta: {error}")))?;
        let mut meta: Value = serde_json::from_str(&raw)
            .map_err(|error| AppError::from(format!("Invalid ACP chat meta: {error}")))?;
        let trimmed: String = title.trim().chars().take(120).collect();
        // 清空 = 放弃手改，回到自动/agent 标题；非空 = 用户手改，之后 agent 不再覆盖。
        meta["titleSource"] = json!(if trimmed.is_empty() {
            TITLE_SOURCE_AUTO
        } else {
            TITLE_SOURCE_USER
        });
        meta["title"] = json!(trimmed);
        meta["updatedAt"] = json!(unix_millis());
        std::fs::write(&path, meta.to_string())
            .map_err(|error| AppError::from(format!("Unable to write ACP chat meta: {error}")))
    }

    /// 删除历史会话记录（meta + 本地转写；agent 侧对话数据不动，仍可凭 id 手动续接）。
    pub fn delete_chat_history(&self, acp_session_id: &str) -> AppResult<()> {
        let path = self
            .meta_path(acp_session_id)
            .ok_or_else(|| AppError::coded("ACP_BAD_SESSION_ID", "ACP session id is invalid"))?;
        transcript::delete(&self.chats_dir, acp_session_id)?;
        if path.exists() {
            std::fs::remove_file(&path).map_err(|error| {
                AppError::from(format!("Unable to delete ACP chat meta: {error}"))
            })?;
        }
        Ok(())
    }

    /// 保存会话的渲染层转写（前端回合结束/退出时整段替换）。只给有 meta 的
    /// 会话落盘：没有历史条目就无从续接，也无从随删除一起回收。
    pub fn save_chat_transcript(&self, acp_session_id: &str, items: Vec<Value>) -> AppResult<()> {
        self.save_chat_transcript_with(acp_session_id, items, None, None)
    }

    /// 历史会话元数据（updatedAt 倒序，最多 100 条）。
    pub fn list_chat_history(&self) -> Vec<Value> {
        let Ok(entries) = std::fs::read_dir(&self.chats_dir) else {
            return Vec::new();
        };
        let mut metas: Vec<Value> = entries
            .flatten()
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "json")
            })
            .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
            .filter_map(|raw| serde_json::from_str::<Value>(&raw).ok())
            .collect();
        metas.sort_by_key(|meta| {
            std::cmp::Reverse(meta.get("updatedAt").and_then(Value::as_i64).unwrap_or(0))
        });
        metas.truncate(100);
        metas
    }

    async fn session(&self, chat_id: &str) -> AppResult<Arc<AcpChatSession>> {
        self.sessions
            .read()
            .await
            .get(chat_id.trim())
            .cloned()
            .ok_or_else(|| {
                AppError::coded_with_params(
                    "ACP_SESSION_NOT_FOUND",
                    "ACP chat session was not found",
                    HashMap::from([("chatId".to_string(), chat_id.to_string())]),
                )
            })
    }
}

pub(super) fn attach_guard(child: &Child) -> AppResult<Option<ProcessGuard>> {
    #[cfg(windows)]
    {
        let Some(handle) = child.raw_handle() else {
            return Err(AppError::coded(
                "ACP_GUARD_FAILED",
                "ACP agent process handle was unavailable for the job guard",
            ));
        };
        ProcessGuard::attach_raw_handle(handle).map(Some)
    }
    #[cfg(unix)]
    {
        let Some(pid) = child.id() else {
            return Err(AppError::coded(
                "ACP_GUARD_FAILED",
                "ACP agent pid was unavailable for the process-group guard",
            ));
        };
        ProcessGuard::attach_pid(pid as i32).map(Some)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = child;
        Ok(None)
    }
}

async fn read_stdout(session: Arc<AcpChatSession>, stdout: ChildStdout) {
    let mut reader = BufReader::new(stdout);
    let mut record = Vec::new();
    loop {
        record.clear();
        match reader.read_until(b'\n', &mut record).await {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = trim_record_ending(&record);
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_slice::<Value>(trimmed) {
                    Ok(message) => route_message(&session, message).await,
                    Err(error) => {
                        // Adapters occasionally write banners to stdout.
                        // Surface it without logging the raw payload.
                        session.emit("protocol_noise", json!({"error": error.to_string()}));
                    }
                }
            }
            Err(error) => {
                finish_after_stdout_closed(
                    session,
                    Some(format!("Failed to read ACP output: {error}")),
                )
                .await;
                return;
            }
        }
    }
    finish_after_stdout_closed(session, None).await;
}

async fn route_message(session: &Arc<AcpChatSession>, message: Value) {
    let method = message.get("method").and_then(Value::as_str);
    let id = message.get("id");
    match (method, id) {
        // Incoming request from the agent.
        (Some(method), Some(id)) => {
            let id = id.clone();
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            if method == "session/request_permission" {
                // 命中自动放行策略就代答，不弹卡，但 emit 通知留痕。kind 解析三级：
                // 请求自带 → tool_call 流里同 id 报过的 → 标题前缀推断（Kimi）。
                let tool_call = params.get("toolCall");
                let tool_call_id = tool_call
                    .and_then(|call| call.get("toolCallId"))
                    .and_then(Value::as_str);
                let cached_kind = tool_call_id.and_then(|call_id| {
                    session
                        .tool_kinds
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .get(call_id)
                        .cloned()
                });
                let tool_kind: Option<String> = tool_call
                    .and_then(|call| call.get("kind"))
                    .and_then(Value::as_str)
                    .filter(|kind| !kind.is_empty())
                    .map(str::to_string)
                    .or(cached_kind)
                    .or_else(|| {
                        tool_call
                            .and_then(|call| call.get("title"))
                            .and_then(Value::as_str)
                            .and_then(infer_tool_kind_from_title)
                            .map(str::to_string)
                    });
                let (approved, wildcard) = {
                    let kinds = session.effective_auto_approve();
                    (
                        auto_approves(&kinds, tool_kind.as_deref()),
                        kinds.iter().any(|kind| kind == AUTO_APPROVE_ALL),
                    )
                };
                let option_id = if approved {
                    pick_auto_approve_option(
                        params
                            .get("options")
                            .and_then(Value::as_array)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]),
                        wildcard,
                    )
                } else {
                    None
                };
                let auto_outcome = if approved && (option_id.is_some() || wildcard) {
                    Some(match option_id {
                        Some(option_id) => {
                            json!({"outcome": {"outcome": "selected", "optionId": option_id}})
                        }
                        None => json!({"outcome": {"outcome": "cancelled"}}),
                    })
                } else {
                    None
                };
                let request_key = permission_request_key(&id);
                let resolution = session
                    .pending_permissions
                    .register(
                        request_key.clone(),
                        id,
                        auto_outcome,
                        |id, outcome| async move { session.respond(&id, Ok(outcome)).await },
                    )
                    .await;
                match resolution {
                    Ok(PermissionResolution::Pending) => {
                        let tool_call_id = params["toolCall"]["toolCallId"].as_str().map(str::to_string);
                        session.pending_permissions.bind_tool_call(&request_key, tool_call_id).await;
                        session.emit(
                            "permission_request", json!({"requestKey": request_key, "params": params}),
                        )
                    }
                    Ok(PermissionResolution::Approved) => session.emit(
                        "notification", json!({
                            "method": "ccpanes/auto-approved", "params": params, "resolvedKind": tool_kind,
                        }),
                    ),
                    // Cancellation also covers requests already travelling on the
                    // wire. They must neither create a new card nor auto-approve.
                    Ok(PermissionResolution::Cancelled) => {},
                    Err(error) => debug!(chat_id = %session.chat_id, error = %error, "failed to answer ACP permission request"),
                }
            } else if method == "elicitation/create" {
                elicitation::register(session, id, params).await;
            } else if method.starts_with("fs/") || method.starts_with("terminal/") {
                // 客户端能力（acp_client_ops）。`terminal/wait_for_exit` 会阻塞到进程退出，
                // 必须离开读循环跑，否则 agent 后续的 session/update 全被卡住。
                let session = session.clone();
                let method = method.to_string();
                let mutation =
                    if matches!(method.as_str(), "fs/write_text_file" | "terminal/create") {
                        Some(session.client_writes.clone().read_owned().await)
                    } else {
                        None
                    };
                tokio::spawn(async move {
                    let _mutation = mutation;
                    let result = if _mutation.is_some()
                        && session.snapshot.read().await.phase != AcpChatPhase::Generating
                    {
                        Err(
                            json!({"code":-32600,"message":"Mutating client tools require an active recorded turn"}),
                        )
                    } else {
                        handle_client_request(&session, &method, &params).await
                    };
                    if let Err(write_error) = session.respond(&id, result).await {
                        debug!(chat_id = %session.chat_id, method = %method, error = %write_error, "failed to answer ACP client request");
                    }
                });
            } else {
                let error = json!({
                    "code": JSONRPC_METHOD_NOT_FOUND,
                    "message": format!("CC-Panes does not support '{method}'"),
                });
                if let Err(write_error) = session.respond(&id, Err(error)).await {
                    debug!(chat_id = %session.chat_id, error = %write_error, "failed to reject ACP request");
                }
            }
        }
        // Notification from the agent.
        (Some(method), None) => {
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            if method == "$/cancel_request" {
                if let Some(id) = params.get("requestId") {
                    if let Some(key) = session.pending_elicitations.cancel_request(id).await {
                        session.emit("elicitation_cancelled", json!({"requestKey":key}));
                    }
                }
            } else if method == "session/update" {
                // agent 可以自主换模式（例如 plan 模式跑完自动切回）；快照要跟上，
                // 否则头部的模式选择器显示陈旧值。
                if let Some(grant) = &session.prepared {
                    grant.observe_update(&params["update"]);
                }
                sync_mode_update_into_snapshot(session, &params).await;
                sync_config_options_into_snapshot(session, &params).await;
                remember_tool_kind(session, &params);
                session
                    .edits
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remember(&params);
                sync_agent_title_into_meta(session, &params).await;
                session.emit("update", params);
            } else {
                // Unknown notifications stay visible for protocol drift.
                session.emit("notification", json!({"method": method, "params": params}));
            }
        }
        // Response to one of our requests.
        (None, Some(id)) => {
            let Some(id) = id.as_u64() else {
                return;
            };
            let sender = session.pending.lock().await.remove(&id);
            if let Some(sender) = sender {
                let result = match message.get("error") {
                    Some(error) if !error.is_null() => Err(error.clone()),
                    _ => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = sender.send(result);
            }
        }
        (None, None) => {
            session.emit(
                "protocol_noise",
                json!({"error": "ACP message had neither method nor id"}),
            );
        }
    }
}

/// Dispatch one agent→client capability request. Every branch answers JSON-RPC
/// errors in-band; only I/O to the agent itself surfaces as `Err` at the call site.
async fn handle_client_request(
    session: &Arc<AcpChatSession>,
    method: &str,
    params: &Value,
) -> super::acp_client_ops::RpcResult {
    use super::acp_client_ops as ops;
    if session.remote {
        return Err(json!({
            "code": JSONRPC_METHOD_NOT_FOUND,
            "message": format!("'{method}' is unavailable in a remote session"),
        }));
    }
    match method {
        "fs/read_text_file" => ops::fs_read_text_file(params).await,
        "fs/write_text_file" => ops::fs_write_text_file(params).await,
        "terminal/create" => {
            let emitter_session = session.clone();
            let origin_run = session.recorded_run_id();
            let emitter: ops::TerminalEmitter = Arc::new(move |payload| {
                if let Some(id) = &origin_run {
                    emitter_session
                        .journal
                        .event(id, "terminal_output", &payload);
                }
                emitter_session.emit_live("terminal_output", payload);
            });
            session
                .terminals
                .create(params, &session.cwd, emitter)
                .await
        }
        "terminal/output" => session.terminals.output(params).await,
        "terminal/wait_for_exit" => session.terminals.wait_for_exit(params).await,
        "terminal/kill" => session.terminals.kill(params).await,
        "terminal/release" => session.terminals.release(params).await,
        other => Err(json!({
            "code": JSONRPC_METHOD_NOT_FOUND,
            "message": format!("CC-Panes does not support '{other}'"),
        })),
    }
}

/// 跑一个完整回合：request → 相位复位 → turn_ended 事件。返回 stopReason，
/// 协议层拒绝时返回 Err（进程退出的终态由 read loop 负责）。
async fn run_turn(
    session: &Arc<AcpChatSession>,
    response: turn::TurnResponse,
) -> AppResult<String> {
    let result = match response {
        Ok(receiver) => AcpChatSession::receive_response("session/prompt", receiver).await,
        Err(error) => Err(error),
    };
    // Completion cannot overwrite a newly admitted turn or overtake cancel.
    let _turn = session.turn_control.lock().await;
    // 回合级权限覆盖随回合结束失效（下一回合在 turn_control 下才可能挂新的）。
    session.set_turn_auto_approve(None);
    elicitation::cancel_all(session).await;
    let engine_id = session.snapshot.read().await.engine_id.clone();
    let notify = |detail: String, is_error: bool| {
        // Automations 的 headless 会话不打扰（结果进运行历史）。
        if session.chat_id.starts_with("auto-") {
            return;
        }
        if let Some(notifier) = session
            .turn_notifier
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
        {
            notifier(AcpTurnNotice {
                chat_id: session.chat_id.clone(),
                engine_id: engine_id.clone(),
                detail,
                is_error,
            });
        }
    };
    match result {
        Ok(response) => {
            let stop_reason = response
                .get("stopReason")
                .and_then(Value::as_str)
                .unwrap_or("end_turn")
                .to_string();
            session.record_event("turn_ended", &json!({"stopReason": stop_reason}));
            session
                .finish_recorded_turn(if stop_reason == "cancelled" {
                    "cancelled"
                } else {
                    "completed"
                })
                .await;
            session.set_phase(AcpChatPhase::Ready).await;
            session.emit("turn_ended", json!({"stopReason": stop_reason}));
            session.emit_state().await;
            notify(stop_reason.clone(), false);
            Ok(stop_reason)
        }
        Err(error) => {
            // Process-exit already emitted a terminal state; only a
            // protocol-level rejection needs surfacing here.
            session.record_event(
                "turn_ended",
                &json!({"stopReason": "error", "error": error.to_string()}),
            );
            session.finish_recorded_turn("failed").await;
            session.set_phase(AcpChatPhase::Ready).await;
            session.emit(
                "turn_ended",
                json!({"stopReason": "error", "error": error.to_string()}),
            );
            session.emit_state().await;
            notify(error.to_string(), true);
            Err(error)
        }
    }
}

/// 历史 meta 的 `titleSource`：auto = 首条 prompt 截取；agent = 引擎经
/// `session_info_update` 给的标题；user = 用户手改（agent 不得覆盖）。
const TITLE_SOURCE_AUTO: &str = "auto";
const TITLE_SOURCE_AGENT: &str = "agent";
const TITLE_SOURCE_USER: &str = "user";

/// acpSessionId 只允许 `[A-Za-z0-9_-]`（≤128）——它直接拼进文件名。
fn meta_path_in(chats_dir: &Path, acp_session_id: &str) -> Option<PathBuf> {
    let id = acp_session_id.trim();
    let safe = !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    safe.then(|| chats_dir.join(format!("{id}.json")))
}

fn read_meta(path: &Path) -> Option<Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
}

/// agent 标题是否应写入 meta：用户手改的不动，其余（无 title / auto / agent）
/// 都让 agent 的更好标题覆盖。旧 meta 没有 titleSource 视为 auto。
pub fn agent_title_should_apply(meta: &Value) -> bool {
    meta.get("titleSource").and_then(Value::as_str) != Some(TITLE_SOURCE_USER)
}

/// `session_info_update.title` → 历史 meta（Claude / Codex / Copilot / Cursor
/// 实测都会在首轮后发一次 agent 生成的标题）。
fn apply_agent_title(chats_dir: &Path, acp_session_id: &str, title: &str) {
    let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        return;
    }
    let Some(path) = meta_path_in(chats_dir, acp_session_id) else {
        return;
    };
    let Some(mut meta) = read_meta(&path) else {
        return;
    };
    if !agent_title_should_apply(&meta) {
        return;
    }
    meta["title"] = json!(title.chars().take(120).collect::<String>());
    meta["titleSource"] = json!(TITLE_SOURCE_AGENT);
    meta["updatedAt"] = json!(unix_millis());
    if let Err(error) = std::fs::write(&path, meta.to_string()) {
        warn!(error = %error, "failed to write agent title into ACP chat meta");
    }
}

/// `session_info_update` → 把 agent 生成的标题写进历史 meta。文件 IO 极小
/// （一个 JSON），且每会话只来一两次，直接在读线程做。
async fn sync_agent_title_into_meta(session: &Arc<AcpChatSession>, params: &Value) {
    let Some(update) = params.get("update") else {
        return;
    };
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("session_info_update") {
        return;
    }
    let Some(title) = update.get("title").and_then(Value::as_str) else {
        return;
    };
    let acp_session_id = session.snapshot.read().await.acp_session_id.clone();
    if let Some(acp_session_id) = acp_session_id {
        apply_agent_title(&session.chats_dir, &acp_session_id, title);
    }
}

/// 记 toolCallId → kind（tool_call / tool_call_update 带 kind 时）。有界：超过
/// 上限整体清空——一轮对话的工具调用远到不了这个数，清空只影响极端长会话里
/// 早已结束的调用。
const TOOL_KIND_CACHE_LIMIT: usize = 512;

fn remember_tool_kind(session: &Arc<AcpChatSession>, params: &Value) {
    let Some(update) = params.get("update") else {
        return;
    };
    let variant = update.get("sessionUpdate").and_then(Value::as_str);
    if !matches!(variant, Some("tool_call") | Some("tool_call_update")) {
        return;
    }
    let (Some(call_id), Some(kind)) = (
        update.get("toolCallId").and_then(Value::as_str),
        update.get("kind").and_then(Value::as_str),
    ) else {
        return;
    };
    if kind.is_empty() {
        return;
    }
    let mut cache = session
        .tool_kinds
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if cache.len() >= TOOL_KIND_CACHE_LIMIT && !cache.contains_key(call_id) {
        cache.clear();
    }
    cache.insert(call_id.to_string(), kind.to_string());
}

/// Replace `configOptions` wholesale and mirror the `mode` / `model` categories into
/// the legacy `modes` / `models` fields so both surfaces agree on the current value.
/// 配置项的 id：ACP 规范字段是 `configId`，但 claude-agent-acp 实测发的是 `id`。
pub fn config_option_id(option: &Value) -> Option<&str> {
    option
        .get("configId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .or_else(|| {
            option
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
        })
}

/// 只带 `id` 的条目补一个 `configId`（原 `id` 保留），下游（桌面 / 手机）统一读 `configId`。
pub fn normalize_config_options(mut options: Value) -> Value {
    if let Value::Array(items) = &mut options {
        for option in items.iter_mut() {
            let missing = option
                .get("configId")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty);
            if !missing {
                continue;
            }
            if let Some(id) = config_option_id(option).map(str::to_string) {
                option["configId"] = Value::String(id);
            }
        }
    }
    options
}

fn apply_config_options(snapshot: &mut AcpChatSnapshot, options: Value) {
    let options = normalize_config_options(options);
    if let Some(items) = options.as_array() {
        for option in items {
            let category = option.get("category").and_then(Value::as_str);
            let Some(current) = option.get("currentValue") else {
                continue;
            };
            match category {
                Some("mode") => {
                    if let Some(modes) = snapshot.modes.as_mut() {
                        modes["currentModeId"] = current.clone();
                    }
                }
                Some("model") => {
                    if let Some(models) = snapshot.models.as_mut() {
                        models["currentModelId"] = current.clone();
                    }
                }
                _ => {}
            }
        }
    }
    snapshot.config_options = Some(options);
}

/// Legacy `set_mode` / `set_model` / `current_mode_update` paths: keep the matching
/// `configOptions` entry's `currentValue` in step so the two surfaces never disagree.
fn mirror_into_config_options(snapshot: &mut AcpChatSnapshot, category: &str, value: &Value) {
    if let Some(Value::Array(options)) = snapshot.config_options.as_mut() {
        for option in options.iter_mut() {
            if option.get("category").and_then(Value::as_str) == Some(category) {
                option["currentValue"] = value.clone();
            }
        }
    }
}

/// `config_option_update` carries the complete option list; the agent sends it when it
/// changes something itself (plan mode finished, model fallback, thinking level bumped
/// by a slash command, …).
async fn sync_config_options_into_snapshot(session: &Arc<AcpChatSession>, params: &Value) {
    let Some(update) = params.get("update") else {
        return;
    };
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("config_option_update") {
        return;
    }
    let Some(options) = update.get("configOptions").filter(|v| v.is_array()) else {
        return;
    };
    {
        let mut snapshot = session.snapshot.write().await;
        apply_config_options(&mut snapshot, options.clone());
    }
    session.emit_state().await;
}

async fn sync_mode_update_into_snapshot(session: &Arc<AcpChatSession>, params: &Value) {
    let update = params.get("update");
    let is_mode_update = update
        .and_then(|u| u.get("sessionUpdate"))
        .and_then(Value::as_str)
        == Some("current_mode_update");
    if !is_mode_update {
        return;
    }
    let Some(mode_id) = update
        .and_then(|u| u.get("currentModeId"))
        .and_then(Value::as_str)
    else {
        return;
    };
    {
        let mut snapshot = session.snapshot.write().await;
        if let Some(modes) = snapshot.modes.as_mut() {
            modes["currentModeId"] = json!(mode_id);
        }
        mirror_into_config_options(&mut snapshot, "mode", &json!(mode_id));
    }
    session.emit_state().await;
}

fn unix_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn permission_request_key(id: &Value) -> String {
    match id {
        Value::Number(number) => format!("n{number}"),
        Value::String(text) => format!("s{text}"),
        other => format!("v{other}"),
    }
}

async fn finish_after_stdout_closed(session: Arc<AcpChatSession>, stdout_error: Option<String>) {
    session.mark_run_interrupted();
    session.terminals.release_all().await;
    let exit_code = session
        .process
        .kill()
        .await
        .ok()
        .and_then(|status| status.code());
    let stderr_tail = session.stderr_tail().await;
    let error = if let Some(stdout_error) = stdout_error {
        Some(stdout_error)
    } else if exit_code.is_some_and(|code| code != 0) {
        if stderr_tail.trim().is_empty() {
            Some(format!(
                "ACP agent exited with code {}",
                exit_code.unwrap_or(-1)
            ))
        } else {
            Some(format!(
                "ACP agent exited with code {}:\n{stderr_tail}",
                exit_code.unwrap_or(-1)
            ))
        }
    } else {
        None
    };
    let phase = if error.is_some() {
        AcpChatPhase::Failed
    } else {
        AcpChatPhase::Exited
    };
    if session.mark_finished(phase, exit_code, error.clone()).await {
        session.emit_state().await;
    }
    session
        .complete_pending_with_error(&error.unwrap_or_else(|| "ACP agent exited".to_string()))
        .await;
    let _turn = session.turn_control.lock().await;
    session.finish_recorded_turn("interrupted").await;
    session.owner.lock().take();
}

async fn read_stderr(session: Arc<AcpChatSession>, stderr: ChildStderr) {
    let mut reader = BufReader::new(stderr);
    let mut record = Vec::new();
    loop {
        record.clear();
        match reader.read_until(b'\n', &mut record).await {
            Ok(0) => return,
            Ok(_) => {
                let line = String::from_utf8_lossy(trim_record_ending(&record))
                    .trim()
                    .to_string();
                if !line.is_empty() {
                    session.push_stderr_line(line).await;
                }
            }
            Err(error) => {
                debug!(error = %error, "ACP stderr reader stopped");
                return;
            }
        }
    }
}

fn trim_record_ending(record: &[u8]) -> &[u8] {
    let record = record.strip_suffix(b"\n").unwrap_or(record);
    record.strip_suffix(b"\r").unwrap_or(record)
}

/// Agent 是否广告 ACP `sessionCapabilities.resume`（能力是对象 `{}`，不是布尔）。
fn supports_session_resume(capabilities: Option<&Value>) -> bool {
    capabilities
        .and_then(|value| value.pointer("/sessionCapabilities/resume"))
        .is_some_and(|value| !value.is_null() && value != &Value::Bool(false))
}

/// http 形态 MCP 服务器 → stdio 形态（cc-panes-ctl mcp-proxy 子命令，stdio 是
/// ACP 基线能力，所有引擎都收）。ctl 解析不到返回 None——调用方退回丢弃。
fn http_to_stdio_fallback(server: &Value, ctl_path: Option<&str>) -> Option<Value> {
    let ctl = ctl_path?;
    let name = server
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("ccpanes");
    Some(json!({
        "name": name,
        "command": ctl,
        "args": ["mcp-proxy"],
        "env": [],
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn session_resume_capability_is_an_object_not_a_bool() {
        // DeepSeek Harness 实测的 initialize：没有 loadSession，只有 sessionCapabilities.resume = {}。
        let dsh = serde_json::json!({
            "mcpCapabilities": {"http": true},
            "sessionCapabilities": {"close": {}, "list": {}, "resume": {}},
        });
        assert!(super::supports_session_resume(Some(&dsh)));
        assert!(!super::supports_session_resume(Some(
            &serde_json::json!({"sessionCapabilities": {"resume": null}})
        )));
        assert!(!super::supports_session_resume(Some(
            &serde_json::json!({"loadSession": true})
        )));
        assert!(!super::supports_session_resume(None));
    }

    #[test]
    fn config_options_accept_id_as_config_id() {
        let options = super::normalize_config_options(serde_json::json!([
            {"id": "model", "category": "model", "currentValue": "opus"},
            {"configId": "effort", "id": "ignored", "currentValue": "high"},
            {"configId": "", "id": "mode"},
            {"name": "no id"}
        ]));
        assert_eq!(options[0]["configId"], "model");
        assert_eq!(options[0]["id"], "model", "original id is kept");
        assert_eq!(options[1]["configId"], "effort");
        assert_eq!(options[2]["configId"], "mode");
        assert!(options[3].get("configId").is_none());
        assert_eq!(super::config_option_id(&options[1]), Some("effort"));
        assert_eq!(
            super::config_option_id(&serde_json::json!({"id": "x"})),
            Some("x")
        );
    }

    use super::*;

    fn kinds(list: &[&str]) -> Vec<String> {
        list.iter().map(|kind| kind.to_string()).collect()
    }

    #[test]
    fn auto_approve_empty_policy_always_asks() {
        assert!(!auto_approves(&[], Some("read")));
        assert!(!auto_approves(&[], None));
    }

    #[test]
    fn http_mcp_falls_back_to_stdio_proxy_when_ctl_resolvable() {
        let server = json!({"type": "http", "name": "ccpanes", "url": "http://127.0.0.1:1/mcp"});
        let fallback = http_to_stdio_fallback(&server, Some("C:/ctl.exe"))
            .expect("ctl resolvable must produce a stdio entry");
        assert_eq!(fallback["name"], json!("ccpanes"));
        assert_eq!(fallback["command"], json!("C:/ctl.exe"));
        assert_eq!(fallback["args"], json!(["mcp-proxy"]));
        assert!(
            fallback.get("type").is_none(),
            "stdio entry must not carry type=http: {fallback}"
        );
    }

    #[test]
    fn http_mcp_is_dropped_when_ctl_missing() {
        let server = json!({"type": "http", "name": "ccpanes"});
        assert!(http_to_stdio_fallback(&server, None).is_none());
    }

    #[test]
    fn auto_approve_wildcard_covers_everything() {
        let policy = kinds(&["*"]);
        assert!(auto_approves(&policy, Some("execute")));
        assert!(auto_approves(&policy, None));
    }

    #[test]
    fn auto_approve_matches_listed_kinds_only() {
        let policy = kinds(&["read", "search"]);
        assert!(auto_approves(&policy, Some("read")));
        assert!(auto_approves(&policy, Some("search")));
        assert!(!auto_approves(&policy, Some("edit")));
        assert!(!auto_approves(&policy, Some("execute")));
    }

    #[test]
    fn auto_approve_missing_kind_is_other() {
        assert!(!auto_approves(&kinds(&["read"]), None));
        assert!(auto_approves(&kinds(&["other"]), None));
        assert!(auto_approves(&kinds(&["other"]), Some("")));
    }

    /// Kimi CLI 实测：权限请求与 tool_call 均不带 kind，标题为 `工具名: 参数`。
    #[test]
    fn infer_kind_from_kimi_style_titles() {
        assert_eq!(
            infer_tool_kind_from_title("Shell: echo acp-probe-ok"),
            Some("execute")
        );
        assert_eq!(
            infer_tool_kind_from_title("WriteFile: probe.txt"),
            Some("edit")
        );
        assert_eq!(
            infer_tool_kind_from_title("StrReplaceFile: existing.txt"),
            Some("edit")
        );
        assert_eq!(
            infer_tool_kind_from_title("ReadFile: existing.txt"),
            Some("read")
        );
        assert_eq!(infer_tool_kind_from_title("Grep: hello"), Some("search"));
        assert_eq!(
            infer_tool_kind_from_title("FetchURL: https://x"),
            Some("fetch")
        );
        assert_eq!(infer_tool_kind_from_title("TaskStop: 3"), None);
        assert_eq!(
            infer_tool_kind_from_title("Print the required shell marker"),
            None
        );
        assert_eq!(infer_tool_kind_from_title(""), None);
    }

    fn options(kinds: &[&str]) -> Vec<Value> {
        kinds
            .iter()
            .enumerate()
            .map(|(index, kind)| json!({"optionId": format!("o{index}"), "kind": kind}))
            .collect()
    }

    /// Claude / Kimi / OpenCode / Copilot 实测的标准三选项：恰好一个 allow_once。
    #[test]
    fn pick_option_standard_approval_selects_allow_once() {
        let claude = options(&["reject_once", "allow_once", "allow_always"]);
        assert_eq!(pick_auto_approve_option(&claude, false), Some(json!("o1")));
        let copilot = options(&["allow_once", "allow_always", "reject_once"]);
        assert_eq!(pick_auto_approve_option(&copilot, false), Some(json!("o0")));
    }

    /// Cursor AskQuestion / Codex 沙箱权限档：多个 allow_once 并列 = 提问，不代答。
    #[test]
    fn pick_option_refuses_multi_choice_questions_per_kind() {
        let question = options(&["allow_once", "allow_once", "allow_once", "reject_once"]);
        assert_eq!(pick_auto_approve_option(&question, false), None);
        let codex_profile = options(&["allow_once", "allow_once", "allow_always", "reject_once"]);
        assert_eq!(pick_auto_approve_option(&codex_profile, false), None);
    }

    /// 通配（Automations）必须推进：多选也取第一个 allow，全拒绝集取第一个。
    #[test]
    fn pick_option_wildcard_always_progresses() {
        let question = options(&["allow_once", "allow_once", "reject_once"]);
        assert_eq!(pick_auto_approve_option(&question, true), Some(json!("o0")));
        let rejects = options(&["reject_once", "reject_always"]);
        assert_eq!(pick_auto_approve_option(&rejects, true), Some(json!("o0")));
        assert_eq!(pick_auto_approve_option(&rejects, false), None);
        assert_eq!(pick_auto_approve_option(&[], true), None);
    }

    #[test]
    fn agent_title_overrides_auto_but_not_user() {
        assert!(agent_title_should_apply(&json!({"title": ""})));
        assert!(agent_title_should_apply(&json!({"title": "first prompt…"})));
        assert!(agent_title_should_apply(&json!({"titleSource": "auto"})));
        assert!(agent_title_should_apply(&json!({"titleSource": "agent"})));
        assert!(!agent_title_should_apply(&json!({"titleSource": "user"})));
    }

    #[test]
    fn apply_agent_title_writes_meta_and_respects_user_rename() {
        let dir = std::env::temp_dir().join(format!(
            "acp-meta-test-{}-{}",
            std::process::id(),
            unix_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sess-1.json");
        std::fs::write(
            &path,
            json!({"title": "帮我看看这个仓库…", "createdAt": 1}).to_string(),
        )
        .unwrap();

        apply_agent_title(&dir, "sess-1", "  Repo walkthrough\n and data flow  ");
        let meta = read_meta(&path).unwrap();
        assert_eq!(meta["title"], json!("Repo walkthrough and data flow"));
        assert_eq!(meta["titleSource"], json!("agent"));

        // 用户手改后 agent 再发标题不得覆盖。
        std::fs::write(
            &path,
            json!({"title": "我的命名", "titleSource": "user"}).to_string(),
        )
        .unwrap();
        apply_agent_title(&dir, "sess-1", "Agent title");
        assert_eq!(read_meta(&path).unwrap()["title"], json!("我的命名"));

        // 非法 id / 空标题 / 不存在的 meta 都静默不写。
        apply_agent_title(&dir, "../evil", "x");
        apply_agent_title(&dir, "sess-1", "   ");
        apply_agent_title(&dir, "missing", "x");
        assert!(!dir.join("missing.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resume_preserves_user_title_ownership_and_other_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let service = AcpChatService::new(dir.path().into());
        service.write_chat_meta("session-1", "fake", "/original", None);
        service
            .rename_chat_history("session-1", "My title")
            .unwrap();
        let path = dir.path().join("session-1.json");
        let mut meta = read_meta(&path).unwrap();
        meta["futureMetadata"] = json!({"pinned": true});
        let created = meta["createdAt"].clone();
        std::fs::write(&path, meta.to_string()).unwrap();

        // A fresh runtime service sees the same persisted conversation on resume.
        let resumed = AcpChatService::new(dir.path().into());
        resumed.write_chat_meta("session-1", "fake", "/resumed", None);
        apply_agent_title(dir.path(), "session-1", "Agent replacement");
        let meta = read_meta(&path).unwrap();
        assert_eq!(meta["title"], "My title");
        assert_eq!(meta["titleSource"], "user");
        assert_eq!(meta["createdAt"], created);
        assert_eq!(meta["futureMetadata"], json!({"pinned": true}));
        assert_eq!(meta["cwd"], "/resumed");
    }

    #[test]
    fn resume_still_accepts_agent_titles_after_user_clears_their_title() {
        let dir = tempfile::tempdir().unwrap();
        let service = AcpChatService::new(dir.path().into());
        service.write_chat_meta("session-2", "fake", "/repo", None);
        service
            .rename_chat_history("session-2", "User title")
            .unwrap();
        service.rename_chat_history("session-2", "").unwrap();
        service.write_chat_meta("session-2", "fake", "/repo", None);
        apply_agent_title(dir.path(), "session-2", "New agent title");
        let meta = read_meta(&dir.path().join("session-2.json")).unwrap();
        assert_eq!(meta["title"], "New agent title");
        assert_eq!(meta["titleSource"], "agent");
    }

    #[test]
    fn pick_option_single_allow_always_is_accepted() {
        let only_always = options(&["allow_always", "reject_once"]);
        assert_eq!(
            pick_auto_approve_option(&only_always, false),
            Some(json!("o0"))
        );
    }

    #[test]
    fn permission_request_keys_distinguish_id_types() {
        assert_eq!(permission_request_key(&json!(7)), "n7");
        assert_eq!(permission_request_key(&json!("7")), "s7");
        assert_ne!(
            permission_request_key(&json!(7)),
            permission_request_key(&json!("7"))
        );
    }

    #[test]
    fn trim_record_ending_strips_crlf() {
        assert_eq!(trim_record_ending(b"{}\r\n"), b"{}");
        assert_eq!(trim_record_ending(b"{}\n"), b"{}");
        assert_eq!(trim_record_ending(b"{}"), b"{}");
    }
}
