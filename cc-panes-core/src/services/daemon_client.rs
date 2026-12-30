#[path = "remote_device_api.rs"]
mod remote_device_api;

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::models::TerminalReplaySnapshot;
use crate::models::{
    CreateSessionRequest, StoreCheckpointOutcome, TerminalCheckpoint, TerminalRecoverySnapshot,
    TerminalSessionProvenance,
};
use crate::models::{ResourcePolicyStatus, SessionResourcePolicy};
use crate::services::terminal_backend::TerminalAdoptionSnapshot;
use crate::services::terminal_service::KillReason;
use crate::services::terminal_service::SessionOutput;
use crate::services::terminal_service::SessionStatus;
use crate::services::SessionStatusInfo;
use crate::utils::error::AppError;
use crate::utils::AppResult;

mod adoption;
mod claims;
mod http_exchange;
mod launch;
mod launch_env;
mod redaction;
mod replay;
mod response;
mod sessions;
mod status;
mod transport;

pub use claims::{ClaimOutcome, FORCE_CLAIM_UNSUPPORTED};
#[cfg(test)]
use http_exchange::find_crlf;
use http_exchange::{exchange_http, ExchangeError, HttpExchange};
#[cfg(test)]
use launch::create_session_body;
#[cfg(test)]
use response::stale_daemon_hint;
use response::{daemon_http_error, parse_json_response, response_code, split_http_response};
pub use status::{
    DaemonOrchestratorStatus, TerminalDaemonManifest, TerminalDaemonStatus,
    DAEMON_CAPABILITY_ORCHESTRATOR_HOST,
};

/// 控制面短超时：health/status/write/resize 等快操作
/// daemon 私有 API：路线 B 编排快照（docs/123 §4.5）。`cc-panes-api` 重导出它，
/// daemon 路由与本客户端共用这一个值。
pub const ORCHESTRATOR_SNAPSHOT_PATH: &str = "/api/orchestrator/snapshot";

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(2);
/// create_session 长超时：daemon 侧同步执行 WSL 冷启动 + 宿主探活 + 配置迁移 + spawn_pty
const CREATE_SESSION_TIMEOUT: Duration = Duration::from_secs(60);
/// kill 超时：daemon 侧同步跑 taskkill /T /F 杀进程树，系统负载高时会超过 2s
const KILL_SESSION_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub struct TerminalDaemonClient {
    addr: String,
    token: String,
    timeout: Duration,
    create_timeout: Duration,
    kill_timeout: Duration,
    /// 本 app 进程的实例身份（docs/61 阶段 2）。随进程生成，重启即换新；
    /// 上个进程残留的租约靠 TTL 自然过期，不需要持久化。
    instance_id: String,
    /// WS 订阅的连接身份（`instanceId=` 查询参数）。daemon 按它给订阅记账隐藏闸门
    /// （`set_hidden_sessions`），所以**永远是本进程的** `app_instance_id()`：随附 web
    /// 服务经 `with_instance_id` 共用桌面的租约身份时，若连接身份也共用，桌面切后台
    /// 上报的 hidden 集合会把手机/平板正在看的同一会话一起掐断。
    connection_id: String,
    /// HTTP/1.1 keep-alive 空闲连接池（Clone 共享）。
    ///
    /// 历史上每个请求新建 TCP 连接并带 `Connection: close`：31 个会话的
    /// watchdog / 状态轮询合计每秒二三十次请求，本机堆出两三千个 TIME_WAIT，
    /// 最终 WSAENOBUFS(10055) 把同一 daemon 的 WebSocket 一并打断 → 回退轮询
    /// → desync 全量重放 → 终端"停住"。复用连接把这个起点直接去掉。
    pool: Arc<Mutex<Vec<TcpStream>>>,
}

/// 进程级实例身份。同一进程内所有 daemon 客户端共享，重启后必然不同。
static APP_INSTANCE_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// 本进程的实例 id。用 pid + 启动时刻，重启后不会与上一个进程撞号。
pub fn app_instance_id() -> &'static str {
    APP_INSTANCE_ID.get_or_init(|| {
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        format!("app-{pid}-{nanos:x}")
    })
}

impl TerminalDaemonClient {
    pub fn new(addr: impl Into<String>, token: impl Into<String>) -> Self {
        Self {
            addr: addr.into(),
            token: token.into(),
            timeout: DEFAULT_TIMEOUT,
            create_timeout: CREATE_SESSION_TIMEOUT,
            kill_timeout: KILL_SESSION_TIMEOUT,
            instance_id: app_instance_id().to_string(),
            connection_id: app_instance_id().to_string(),
            pool: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// 覆盖**租约**身份（`X-CC-Panes-Instance` 头与 claim 的 `appInstanceId`）。
    ///
    /// 不影响 WS 连接身份（见 `connection_id`）：共用租约身份的进程仍各自记账隐藏闸门。
    pub fn with_instance_id(mut self, instance_id: impl Into<String>) -> Self {
        self.instance_id = instance_id.into();
        self
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    /// 租约身份是否借自另一个进程（随附 web 服务共用桌面身份）。
    ///
    /// 此时 daemon 的租约按 owner 比对，分不清「桌面持有」与「本进程持有」：本进程不能
    /// 发 `DELETE .../claim`，否则会释放掉桌面正在用的写租约。
    pub fn shares_lease_identity(&self) -> bool {
        self.instance_id != self.connection_id
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_create_timeout(mut self, timeout: Duration) -> Self {
        self.create_timeout = timeout;
        self
    }

    pub fn with_kill_timeout(mut self, timeout: Duration) -> Self {
        self.kill_timeout = timeout;
        self
    }

    pub fn from_manifest(manifest: TerminalDaemonManifest) -> Self {
        Self::new(manifest.addr, manifest.token)
    }

    pub fn from_manifest_path(path: impl AsRef<Path>) -> AppResult<Self> {
        let data = std::fs::read_to_string(path).map_err(AppError::from)?;
        let manifest: TerminalDaemonManifest =
            serde_json::from_str(&data).map_err(|error| AppError::from(error.to_string()))?;
        Ok(Self::from_manifest(manifest))
    }

    pub fn addr(&self) -> &str {
        &self.addr
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn websocket_url(&self, session_id: &str) -> String {
        format!(
            "ws://{}/ws/{}?token={}&instanceId={}",
            self.addr,
            urlencoding::encode(session_id),
            urlencoding::encode(&self.token),
            urlencoding::encode(&self.connection_id)
        )
    }

    /// 客户端存在性控制连接 URL（kind: desktop 计入 desktopClientCount / web 不计入）。
    ///
    /// instanceId 与 per-session WS 用同一个（批3 闸门接线）：daemon 按它把
    /// control 连接上报的 hidden 集合关联到该实例的全部会话订阅。
    pub fn websocket_control_url(&self, kind: &str) -> String {
        format!(
            "ws://{}/ws/control?token={}&kind={}&instanceId={}",
            self.addr,
            urlencoding::encode(&self.token),
            urlencoding::encode(kind),
            urlencoding::encode(&self.connection_id)
        )
    }

    pub fn health(&self) -> AppResult<()> {
        self.get_json::<serde_json::Value>("/api/health", false)
            .map(|_| ())
    }

    pub fn status(&self) -> AppResult<TerminalDaemonStatus> {
        self.get_json("/api/daemon/status", true)
    }

    pub fn web_companion(
        &self,
        operation: super::web_companion::Operation,
    ) -> AppResult<super::web_companion::Reply> {
        let body =
            serde_json::to_string(&operation).map_err(|error| AppError::from(error.to_string()))?;
        let response = self.request_with_timeout(
            "POST",
            super::web_companion::PATH,
            true,
            Some(&body),
            std::time::Duration::from_secs(7),
        )?;
        parse_json_response(&response)
    }

    pub fn shared_mcp_operation(
        &self,
        request: super::shared_mcp_owner::Operation,
    ) -> AppResult<super::shared_mcp_owner::Reply> {
        let body =
            serde_json::to_string(&request).map_err(|error| AppError::from(error.to_string()))?;
        let response = self.request("POST", super::shared_mcp_owner::PATH, true, Some(&body))?;
        parse_json_response(&response)
    }

    pub fn rotate_host_token(&self, epoch: i64) -> AppResult<()> {
        self.post_empty(
            "/api/orchestrator/rotate-token",
            true,
            &serde_json::json!({"epoch":epoch}),
        )
    }

    pub const IDLE_SHUTDOWN_CAPABILITY: &'static str = "idle_shutdown_v1";
    pub const IDLE_SHUTDOWN_PATH: &'static str = "/api/daemon/shutdown-if-idle";

    /// A refusal leaves this daemon in service. Never retry a refused or failed
    /// conditional request via the unconditional stop endpoint.
    pub fn shutdown_if_idle(&self) -> AppResult<bool> {
        #[derive(Deserialize)]
        struct Reply {
            accepted: bool,
        }
        let response = self.request("POST", Self::IDLE_SHUTDOWN_PATH, true, None)?;
        Ok(parse_json_response::<Reply>(&response)?.accepted)
    }

    pub fn shutdown(&self) -> AppResult<()> {
        self.request_empty("POST", "/api/daemon/shutdown", true, None)
    }

    pub fn set_temporary_ssh_password(&self, machine_id: &str, password: &str) -> AppResult<()> {
        self.post_empty(
            "/api/ssh-credentials/temporary",
            true,
            &serde_json::json!({
                "machineId": machine_id,
                "password": password,
            }),
        )
    }

    /// 把主程序读好的供应商密钥推给 daemon 的内存（不落盘），与 SSH 密码同一条路。
    ///
    /// 返回 `false` 表示 daemon 太旧、没有这个端点（404 / 405）：它也读不懂新格式的
    /// `providers.json`，调用方不应继续用它做托管启动。
    pub fn set_temporary_provider_secrets(
        &self,
        entries: &HashMap<String, String>,
    ) -> AppResult<bool> {
        let body = serde_json::to_string(&serde_json::json!({ "entries": entries }))
            .map_err(|error| AppError::from(error.to_string()))?;
        let response =
            self.request("POST", "/api/provider-secrets/temporary", true, Some(&body))?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 || status == 405 {
            return Ok(false);
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        Ok(true)
    }
}

fn session_path(session_id: &str, suffix: &str) -> String {
    format!(
        "/api/sessions/{}{}",
        urlencoding::encode(session_id),
        suffix
    )
}

#[cfg(test)]
#[path = "daemon_client/retry_tests.rs"]
mod retry_tests;

#[cfg(test)]
#[path = "daemon_client_tests.rs"]
mod tests;
