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

/// 控制面短超时：health/status/write/resize 等快操作
/// daemon 私有 API：路线 B 编排快照（docs/123 §4.5）。`cc-panes-api` 重导出它，
/// daemon 路由与本客户端共用这一个值。
pub const ORCHESTRATOR_SNAPSHOT_PATH: &str = "/api/orchestrator/snapshot";

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(2);
/// create_session 长超时：daemon 侧同步执行 WSL 冷启动 + 宿主探活 + 配置迁移 + spawn_pty
const CREATE_SESSION_TIMEOUT: Duration = Duration::from_secs(60);
/// kill 超时：daemon 侧同步跑 taskkill /T /F 杀进程树，系统负载高时会超过 2s
const KILL_SESSION_TIMEOUT: Duration = Duration::from_secs(15);
/// 空闲 keep-alive 连接池上限。daemon 请求是突发的短调用，几条就够；多了只是占 fd。
const POOL_MAX_IDLE: usize = 4;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TerminalDaemonManifest {
    pub addr: String,
    pub token: String,
    pub pid: u32,
    pub started_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TerminalDaemonStatus {
    pub status: String,
    pub version: String,
    /// Hash captured by the daemon at startup. Missing on legacy daemons.
    #[serde(default)]
    pub binary_sha256: Option<String>,
    pub pid: u32,
    pub addr: String,
    pub started_at: u64,
    pub session_count: usize,
    /// 桌面控制 WS 客户端数。`None` = 旧 daemon 无此字段（消费方应 fail-closed）。
    #[serde(default)]
    pub desktop_client_count: Option<usize>,
    /// daemon 是否支持写权限租约。`None` = 旧 daemon 无此字段。
    /// 消费方必须把缺失当作**不支持**并禁用自动接管——评审 #11：claim 路由 404
    /// 只保证"调用不报错"，完全没有互斥，把它当已授权会让两个实例同时写同一 PTY。
    #[serde(default)]
    pub claims_supported: Option<bool>,
    /// daemon 侧保持唤醒状态。`None` = 旧 daemon 无此字段。
    #[serde(default)]
    pub keep_awake: Option<crate::services::keep_awake::KeepAwakeStatus>,
    /// daemon 能力（docs/123 §4.1），例如 `orchestrator_host_v1`。旧 daemon 无此字段 → 空。
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// 编排宿主状态（docs/123 §3.7）。`None` = 不认识 route B 的旧 daemon。
    #[serde(default)]
    pub orchestrator: Option<DaemonOrchestratorStatus>,
}

/// daemon 能当编排宿主（route B S8）。
pub const DAEMON_CAPABILITY_ORCHESTRATOR_HOST: &str = "orchestrator_host_v1";

/// `/api/daemon/status` 的 `orchestrator` 字段（docs/123 §3.7）。所有字段都可缺省：
/// 新旧 daemon 之间只按「缺失即降级」读（CLAUDE.md:355）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DaemonOrchestratorStatus {
    /// 以 `--orchestrator-host` 启动、没有被硬关：宿主 supervisor 在运行。
    #[serde(default)]
    pub enabled: bool,
    /// 最近一次判定时有资格申请（开关不是 `desktop`、follower 在窗口内可写）。
    #[serde(default)]
    pub eligible: bool,
    /// 此刻是编排宿主。
    #[serde(default)]
    pub host: bool,
    /// `disabled` / `standby` / `acquiring` / `binding` / `bindFailed` / `hosting` /
    /// `draining` / `stopped`。
    #[serde(default)]
    pub phase: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_epoch: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// 在途工作数；桌面换代守卫在它 > 0 时推迟（§3.7）。
    #[serde(default)]
    pub inflight_launches: u32,
}

impl DaemonOrchestratorStatus {
    pub fn disabled(reason: &str) -> Self {
        Self {
            phase: "disabled".to_string(),
            reason: Some(reason.to_string()),
            ..Self::default()
        }
    }
}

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

#[derive(Debug, Default)]
enum ResponseField<T> {
    #[default]
    Missing,
    Present(Option<T>),
}

impl<'de, T> Deserialize<'de> for ResponseField<T>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Option::<T>::deserialize(deserializer).map(Self::Present)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateSessionResponse {
    session_id: String,
    #[serde(default)]
    reused_existing: bool,
    #[serde(default)]
    resolved_model_id: ResponseField<String>,
    /// 旧 daemon 不回这个字段 → None（不知道实际用了哪个账号）。
    #[serde(default)]
    resolved_account_id: Option<String>,
    /// 同上：旧 daemon 不回 → None（落库时退回请求里的供应商）。
    #[serde(default)]
    resolved_provider_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WriteSessionRequest<'a> {
    data: &'a str,
    /// 缺省 = 用户输入。旧 daemon 不认这个字段，serde 会忽略，降级为原行为。
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SubmitSessionRequest<'a> {
    text: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResizeSessionRequest {
    cols: u16,
    rows: u16,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HookStatusRequest {
    status: SessionStatus,
}

/// 强制抢占被运行中的 daemon 拒绝（旧 daemon 不认识 `force`）。前端据此降级为「暂不支持」。
pub const FORCE_CLAIM_UNSUPPORTED: &str = "FORCE_CLAIM_UNSUPPORTED";

fn response_code(body: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| value.get("code")?.as_str().map(str::to_string))
}

/// 一次 claim / 续租请求的裁决（见 `TerminalDaemonClient::claim_session_outcome`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// 本实例持有（含老 daemon 无租约路由的兼容放行）。
    Granted,
    /// 409：另一个实例持有有效租约。
    HeldByOther,
    /// 新 daemon 明确回 `SESSION_NOT_FOUND`：会话已退出/被回收，没有租约可言。
    SessionGone,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClaimSessionRequest<'a> {
    app_instance_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    ttl_ms: Option<u64>,
    /// 强制抢占（只在 true 时序列化，普通 claim/续租的请求体保持原样）。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    force: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FindByLaunchResponse {
    session_id: String,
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

    pub fn create_session(&self, request: CreateSessionRequest) -> AppResult<String> {
        self.create_session_with_outcome(request)
            .map(|outcome| outcome.session_id)
    }

    pub fn create_session_with_outcome(
        &self,
        request: CreateSessionRequest,
    ) -> AppResult<crate::services::CreateSessionOutcome> {
        let expected_session_id = request.expected_saved_session_id.clone();
        let requested_model_id = request.model_id.clone();
        let body = create_session_body(&request, super::sidecar_resource::process_resource_dir())?;
        let response = self.request_with_timeout(
            "POST",
            "/api/sessions",
            true,
            Some(&body),
            self.create_timeout,
        )?;
        let parsed: CreateSessionResponse = parse_json_response(&response)?;
        Ok(crate::services::CreateSessionOutcome {
            reused_existing: parsed.reused_existing
                || expected_session_id.as_deref() == Some(parsed.session_id.as_str()),
            session_id: parsed.session_id,
            resolved_model_id: match parsed.resolved_model_id {
                ResponseField::Missing => requested_model_id,
                ResponseField::Present(model_id) => model_id,
            },
            resolved_account_id: parsed.resolved_account_id,
            resolved_provider_id: parsed.resolved_provider_id,
        })
    }

    pub fn list_sessions(&self) -> AppResult<Vec<SessionStatusInfo>> {
        self.get_json("/api/sessions", true)
    }

    pub fn get_terminal_flow_diagnostics(
        &self,
        session_id: &str,
    ) -> AppResult<Option<crate::services::terminal_output_flow::OutputFlowDiagnostics>> {
        let response =
            self.request("GET", &session_path(session_id, "/output-flow"), true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 {
            return Ok(None); // Legacy daemon does not expose this route.
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))
    }

    /// 脱敏网关的会话统计（docs/117）。`None` = 不经网关，或旧 daemon 没有这条路由。
    pub fn get_redaction_stats(
        &self,
        session_id: &str,
    ) -> AppResult<Option<crate::services::redact_gateway::RedactionStats>> {
        Ok(self.get_redaction_route(session_id)?.flatten())
    }

    /// 外层 `None` = 旧 daemon 没有这条路由（404/405，答不了）；
    /// `Some(None)` = daemon 明确答「该会话没登记网关路由」。
    pub fn get_redaction_route(
        &self,
        session_id: &str,
    ) -> AppResult<Option<Option<crate::services::redact_gateway::RedactionStats>>> {
        let response = self.request("GET", &session_path(session_id, "/redactions"), true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 || status == 405 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        serde_json::from_str(body)
            .map(Some)
            .map_err(|error| AppError::from(error.to_string()))
    }

    /// 启动前确认 daemon 能做脱敏网关（docs/117）：让它立刻重读设置，回答它是否看到开关已开。
    ///
    /// `Ok(None)` = 旧 daemon 没有这条路由——它会无视开关直连上游，调用方必须拒绝启动。
    pub fn prepare_redact_gateway(&self) -> AppResult<Option<bool>> {
        let response = self.request("POST", "/api/redact-gateway/prepare", true, Some("{}"))?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 || status == 405 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        let parsed: serde_json::Value =
            serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))?;
        Ok(Some(
            parsed.get("enabled").and_then(serde_json::Value::as_bool) == Some(true),
        ))
    }

    /// 该走脱敏网关的启动：daemon 必须认得预检路由，且重读设置后确实看到开关已开。
    /// 桌面与 web 两条创建路径共用（失败关闭：旧 daemon 会悄悄直连上游）。
    pub fn ensure_redact_gateway(&self, required: bool) -> AppResult<()> {
        if !required {
            return Ok(());
        }
        match self.prepare_redact_gateway()? {
            Some(true) => Ok(()),
            Some(false) => Err(AppError::coded(
                crate::services::redact_gateway::REDACT_GATEWAY_UNAVAILABLE,
                "The terminal daemon does not see the redact gateway setting yet; the launch was refused so it cannot reach the provider directly",
            )),
            None => Err(AppError::coded(
                "REDACT_GATEWAY_DAEMON_UNSUPPORTED",
                "The running terminal daemon predates the redact gateway and would send requests to the provider directly; close the existing sessions (or restart CC-Panes) so the daemon can be replaced",
            )),
        }
    }

    pub fn get_session_status(&self, session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
        let response = self.request("GET", &session_path(session_id, "/status"), true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        let status =
            serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))?;
        Ok(Some(status))
    }

    /// 探测 daemon 是否支持写权限租约（评审 #11 的 capability 协商）。
    ///
    /// 失败或字段缺失一律返回 `false`（fail-closed）：调用方据此禁用自动接管。
    pub fn claims_supported(&self) -> bool {
        self.status()
            .ok()
            .and_then(|status| status.claims_supported)
            .unwrap_or(false)
    }

    /// 申请或续租会话写权限（docs/61 阶段 2）。
    ///
    /// 返回 `Ok(true)` = 本实例持有；`Ok(false)` = 被别的实例持有（409）或新 daemon
    /// 明确返回 `SESSION_NOT_FOUND`，调用方应退化成只读，**不要重试抢占**。
    ///
    /// 老 daemon 的未知路由通常返回 404（部分实现返回 405），两者都兼容放行；但
    /// **不能**据此认为拿到了互斥——是否真有裁决要看 `claims_supported()`（评审 #11）。
    pub fn claim_session(&self, session_id: &str, ttl_ms: Option<u64>) -> AppResult<bool> {
        Ok(self.claim_session_outcome(session_id, ttl_ms)? == ClaimOutcome::Granted)
    }

    /// 与 `claim_session` 同一请求，但区分「被别的实例持有」和「会话已不存在」。
    ///
    /// 续租线程必须分开处理两者：会话自然退出/被回收后续租拿到的 `SESSION_NOT_FOUND`
    /// 不是丢租——若照丢租上报，前端会给一个已经死掉的会话挂上「写权限由另一个
    /// CC-Panes 实例持有」横幅（单实例下表现为「自己抢自己」）。
    pub fn claim_session_outcome(
        &self,
        session_id: &str,
        ttl_ms: Option<u64>,
    ) -> AppResult<ClaimOutcome> {
        let body = serde_json::to_string(&ClaimSessionRequest {
            app_instance_id: &self.instance_id,
            ttl_ms,
            force: false,
        })
        .map_err(|error| AppError::from(error.to_string()))?;
        let response = self.request(
            "POST",
            &session_path(session_id, "/claim"),
            true,
            Some(&body),
        )?;
        let (status, body) = split_http_response(&response)?;
        match status {
            // 409 被他人持有，不该继续写。
            409 => Ok(ClaimOutcome::HeldByOther),
            // Axum 对未知路由也返回 404。只有新 daemon 的结构化错误码能证明会话
            // 确实不存在；其余 404 按旧 daemon 兼容处理，能力仍由 status 字段裁决。
            404 if response_code(body).as_deref() == Some("SESSION_NOT_FOUND") => {
                Ok(ClaimOutcome::SessionGone)
            }
            404 => Ok(ClaimOutcome::Granted),
            // 405 路由不存在（老 daemon）：放行写入，但没有互斥保证。
            405 => Ok(ClaimOutcome::Granted),
            code if (200..300).contains(&code) => Ok(ClaimOutcome::Granted),
            code => Err(daemon_http_error(code, body)),
        }
    }

    /// **强制**抢占会话写权限：无视现持有者（用户显式「抢回写权限」）。
    ///
    /// 返回 `Ok(true)` = 已持有；`Ok(false)` = 会话已不存在（新 daemon 的
    /// `SESSION_NOT_FOUND`）。前任持有者由其续租线程在下一轮拿到 409 后自行降只读。
    ///
    /// 兼容旧 daemon（不认识 `force` 字段、静默按普通 claim 裁决）：
    /// - 409：新 daemon 对 force **永不回 409**，所以这必然是旧 daemon → 明确报错
    ///   `FORCE_CLAIM_UNSUPPORTED`，绝不当成功（否则终端仍只读却显示「已抢回」）；
    /// - 2xx 但响应缺 `forced`：旧 daemon 按普通 claim 批准（对侧租约已过期），
    ///   写权限是真的拿到了，照常返回 true；
    /// - 未结构化 404 / 405：daemon 根本没有租约裁决，写入本就放行，与普通 claim 同口径。
    pub fn force_claim_session(&self, session_id: &str) -> AppResult<bool> {
        let body = serde_json::to_string(&ClaimSessionRequest {
            app_instance_id: &self.instance_id,
            ttl_ms: None,
            force: true,
        })
        .map_err(|error| AppError::from(error.to_string()))?;
        let response = self.request(
            "POST",
            &session_path(session_id, "/claim"),
            true,
            Some(&body),
        )?;
        let (status, body) = split_http_response(&response)?;
        match status {
            409 => Err(AppError::coded(
                FORCE_CLAIM_UNSUPPORTED,
                "running terminal daemon does not support force-claiming a session; restart the daemon after upgrading",
            )),
            404 => Ok(response_code(body).as_deref() != Some("SESSION_NOT_FOUND")),
            405 => Ok(true),
            code if (200..300).contains(&code) => {
                let forced = serde_json::from_str::<serde_json::Value>(body)
                    .ok()
                    .and_then(|value| value.get("forced")?.as_bool())
                    .unwrap_or(false);
                if !forced {
                    tracing::warn!(
                        session_id,
                        "daemon granted force claim without `forced` marker (legacy daemon, lease was free)"
                    );
                }
                Ok(true)
            }
            code => Err(daemon_http_error(code, body)),
        }
    }

    /// 释放写权限租约。老 daemon 无此路由时静默成功。
    pub fn release_session_claim(&self, session_id: &str) -> AppResult<()> {
        let body = serde_json::to_string(&ClaimSessionRequest {
            app_instance_id: &self.instance_id,
            ttl_ms: None,
            force: false,
        })
        .map_err(|error| AppError::from(error.to_string()))?;
        let response = self.request(
            "DELETE",
            &session_path(session_id, "/claim"),
            true,
            Some(&body),
        )?;
        let (status, body) = split_http_response(&response)?;
        match status {
            404 | 405 | 409 => Ok(()),
            code if (200..300).contains(&code) => Ok(()),
            code => Err(daemon_http_error(code, body)),
        }
    }

    /// 当前所有有效租约：sessionId → ownerInstanceId。老 daemon 返回空表。
    pub fn list_session_claims(&self) -> AppResult<std::collections::HashMap<String, String>> {
        let response = self.request("GET", "/api/sessions/claims", true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 || status == 405 {
            return Ok(std::collections::HashMap::new());
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))
    }

    /// 已捕获的 resume id 身份事件全集，用于补拉 control 通道漏投的部分。
    ///
    /// 端点是后加的：旧 daemon 上必然 404/405，按既有分级原则降级成空列表
    /// （补拉本就是尽力而为的兜底，缺了只是回到没有兜底的状态）。
    pub fn list_identity_events(&self) -> AppResult<Vec<serde_json::Value>> {
        let response = self.request("GET", "/api/sessions/identity", true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 || status == 405 {
            return Ok(Vec::new());
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        let parsed: serde_json::Value =
            serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))?;
        Ok(parsed
            .get("events")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    /// 认领快照。
    ///
    /// daemon 是跨 app 重启存活的锚点：升级 app 后**旧 daemon 仍在跑**，
    /// 而本端点是后加的，旧 daemon 上必然 404。
    /// 直接把 404/405 当失败会让前端落到兜底文案「无法确认 daemon 会话归属」——
    /// 那是一条没有出路的死胡同，且恰好在版本错配（最需要提示）时触发。
    ///
    /// 按既有分级原则（同文件 `get_session_provenance` 已如此处理）：
    /// 端点**缺失** → 降级成「不支持认领」的空快照，让上层走已经设计好的
    /// `claims-unsupported` 路径（提示可人工接管）；其余错误仍然硬失败。
    /// 拉一次编排快照（原样 JSON，由调用方按 `cc-panes-api` 的 DTO 解析）。
    /// 旧 daemon 没有这条路由（404 / 405）时返回 `None`，调用方据此跳过补播。
    pub fn orchestrator_snapshot(&self) -> AppResult<Option<serde_json::Value>> {
        let response = self.request("GET", ORCHESTRATOR_SNAPSHOT_PATH, true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 || status == 405 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        serde_json::from_str(body)
            .map(Some)
            .map_err(|error| AppError::from(error.to_string()))
    }

    pub fn adoption_snapshot(&self) -> AppResult<TerminalAdoptionSnapshot> {
        let response = self.request("GET", "/api/sessions/adoption-snapshot", true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 || status == 405 {
            tracing::warn!(
                status,
                "daemon has no adoption-snapshot endpoint (older binary); \
                 degrading to claims-unsupported instead of blocking restore"
            );
            return Ok(TerminalAdoptionSnapshot {
                claims_supported: false,
                daemon_generation: None,
                owner_instance_id: None,
                captured_at_ms: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_millis() as u64)
                    .unwrap_or(0),
                complete: false,
                sessions: self.list_sessions()?,
                claims: std::collections::HashMap::new(),
                provenance: std::collections::HashMap::new(),
            });
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))
    }

    pub fn get_session_provenance(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalSessionProvenance>> {
        let response = self.request("GET", &session_path(session_id, "/provenance"), true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 || status == 405 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        serde_json::from_str(body)
            .map(Some)
            .map_err(|error| AppError::from(error.to_string()))
    }

    pub fn write_session(&self, session_id: &str, data: &str) -> AppResult<()> {
        self.write_session_with_source(session_id, data, None)
    }

    /// `source = Some("system")` 表示这是前端代答的查询回复：会话活在 daemon 进程，
    /// ECHO 判定必须由持有 PTY 的那一侧做，所以来源要随请求过去。
    pub fn write_session_with_source(
        &self,
        session_id: &str,
        data: &str,
        source: Option<&str>,
    ) -> AppResult<()> {
        self.post_empty(
            &session_path(session_id, "/write"),
            true,
            &WriteSessionRequest { data, source },
        )
    }

    pub fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
        self.post_empty(
            &session_path(session_id, "/submit"),
            true,
            &SubmitSessionRequest { text },
        )
    }

    pub fn resize_session(&self, session_id: &str, cols: u16, rows: u16) -> AppResult<()> {
        self.post_empty(
            &session_path(session_id, "/resize"),
            true,
            &ResizeSessionRequest { cols, rows },
        )
    }

    pub fn kill_session(&self, session_id: &str) -> AppResult<()> {
        self.kill_session_with_reason(session_id, KillReason::Unknown)
    }

    /// 带来源的 kill。reason 走 query 参数：旧 daemon 忽略未知 query，天然向后兼容。
    pub fn kill_session_with_reason(&self, session_id: &str, reason: KillReason) -> AppResult<()> {
        let path = format!(
            "{}?reason={}",
            session_path(session_id, ""),
            reason.as_str()
        );
        let response = self.request_with_timeout("DELETE", &path, true, None, self.kill_timeout)?;
        let (status, body) = split_http_response(&response)?;
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        Ok(())
    }

    /// Cancel a launch that may still be inside daemon-side synchronous creation. Older daemons
    /// do not expose the launch endpoint, so fall back to launch-id lookup plus idempotent kill.
    pub fn cancel_launch(&self, launch_id: &str) -> AppResult<()> {
        if launch_id.trim().is_empty() {
            return Ok(());
        }
        let path = format!("/api/launches/{}", urlencoding::encode(launch_id));
        let response = self.request_with_timeout("DELETE", &path, true, None, self.kill_timeout)?;
        let (status, body) = split_http_response(&response)?;
        if (200..300).contains(&status) {
            return Ok(());
        }
        if status == 404 || status == 405 {
            if let Some(session_id) = self.find_session_id_by_launch_id(launch_id)? {
                return self.kill_session_with_reason(&session_id, KillReason::LaunchTimeout);
            }
            return Ok(());
        }
        Err(daemon_http_error(status, body))
    }

    pub fn find_session_id_by_launch_id(&self, launch_id: &str) -> AppResult<Option<String>> {
        if launch_id.trim().is_empty() {
            return Ok(None);
        }
        let path = format!("/api/sessions-by-launch/{}", urlencoding::encode(launch_id));
        let response = self.request("GET", &path, true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        let parsed: FindByLaunchResponse =
            serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))?;
        Ok(Some(parsed.session_id))
    }

    pub fn apply_hook_status(&self, session_id: &str, status: SessionStatus) -> AppResult<()> {
        let body = serde_json::to_string(&HookStatusRequest { status })
            .map_err(|error| AppError::from(error.to_string()))?;
        let response = self.request(
            "POST",
            &session_path(session_id, "/hook-status"),
            true,
            Some(&body),
        )?;
        let (status_code, body) = split_http_response(&response)?;
        // 会话已退出（404）不算错误——状态回写本就是尽力而为。
        if status_code == 404 || (200..300).contains(&status_code) {
            return Ok(());
        }
        Err(daemon_http_error(status_code, body))
    }

    /// POST `/api/sessions/{id}/resource-policy`（0.12.22）。
    ///
    /// 版本偏斜：0.12.21 的 daemon 没这条路由，axum 回裸 404（无结构化 code）→
    /// `Unsupported("daemon too old")`，UI 显示"不支持"而非报错；结构化 `NOT_FOUND` =
    /// 会话已退出。
    pub fn set_resource_policy(
        &self,
        session_id: &str,
        policy: &SessionResourcePolicy,
    ) -> AppResult<ResourcePolicyStatus> {
        let body =
            serde_json::to_string(policy).map_err(|error| AppError::from(error.to_string()))?;
        let response = self.request(
            "POST",
            &session_path(session_id, "/resource-policy"),
            true,
            Some(&body),
        )?;
        let (status_code, body) = split_http_response(&response)?;
        if (200..300).contains(&status_code) {
            return serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()));
        }
        if status_code == 404 || status_code == 405 {
            let structured_code = serde_json::from_str::<serde_json::Value>(body)
                .ok()
                .and_then(|value| value.get("code")?.as_str().map(str::to_string));
            return Ok(match structured_code.as_deref() {
                Some("NOT_FOUND") => ResourcePolicyStatus::unsupported("session not found"),
                _ => ResourcePolicyStatus::unsupported(
                    "daemon too old: resource-policy route missing",
                ),
            });
        }
        Err(daemon_http_error(status_code, body))
    }

    /// 清 Job 内存越线告警（W5）。旧 daemon 无此路由（裸 404/405）→ `Ok(false)`：
    /// 它也不会产生这种告警，没什么可清。结构化 NOT_FOUND（会话已退出）同样 `Ok(false)`。
    pub fn clear_job_memory_warning(&self, session_id: &str) -> AppResult<bool> {
        let response = self.request(
            "POST",
            &session_path(session_id, "/job-memory-warning/clear"),
            true,
            Some("{}"),
        )?;
        let (status_code, body) = split_http_response(&response)?;
        if (200..300).contains(&status_code) {
            let value: serde_json::Value =
                serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))?;
            return Ok(value
                .get("cleared")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false));
        }
        if status_code == 404 || status_code == 405 {
            return Ok(false);
        }
        Err(daemon_http_error(status_code, body))
    }

    pub fn get_session_output(&self, session_id: &str, lines: usize) -> AppResult<SessionOutput> {
        self.get_json(
            &format!("{}?lines={}", session_path(session_id, "/output"), lines),
            true,
        )
    }

    pub fn get_session_replay_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalReplaySnapshot>> {
        let response = self.request("GET", &session_path(session_id, "/snapshot"), true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        let snapshot =
            serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))?;
        Ok(Some(snapshot))
    }

    /// 读取 checkpoint+delta 结构化恢复快照（M3b-3）。
    ///
    /// 404/405 分级同 upload_checkpoint：结构化 NOT_FOUND = 会话真没了
    /// （返回 Ok(None)，与旧 get_session_replay_snapshot 口径一致）；
    /// 无结构化 code = 旧 daemon 缺路由 → CHECKPOINT_UNSUPPORTED
    /// （调用方回落旧 /snapshot 端点）。
    pub fn get_session_recovery_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalRecoverySnapshot>> {
        self.read_recovery_snapshot(session_id)
    }

    // Web and daemon use different wire types for 64-bit checkpoint epochs.
    // Share HTTP handling (including the legacy 404/405 distinction) only.
    fn read_recovery_snapshot<T: serde::de::DeserializeOwned>(
        &self,
        session_id: &str,
    ) -> AppResult<Option<T>> {
        let response = self.request(
            "GET",
            &session_path(session_id, "/recovery-snapshot"),
            true,
            None,
        )?;
        let (status, body) = split_http_response(&response)?;
        let structured_code = |body: &str| {
            serde_json::from_str::<serde_json::Value>(body)
                .ok()
                .and_then(|value| value.get("code")?.as_str().map(str::to_string))
        };
        match status {
            code if (200..300).contains(&code) => {
                let snapshot = serde_json::from_str(body)
                    .map_err(|error| AppError::from(error.to_string()))?;
                Ok(Some(snapshot))
            }
            404 | 405 => {
                if structured_code(body).as_deref() == Some("NOT_FOUND") {
                    Ok(None)
                } else {
                    Err(AppError::coded(
                        "CHECKPOINT_UNSUPPORTED",
                        format!("daemon has no recovery-snapshot endpoint (HTTP {status})"),
                    ))
                }
            }
            code => Err(daemon_http_error(code, body)),
        }
    }

    /// 上传前端拍摄的终端画面照片（M3b-2）。
    ///
    /// - 200 → `Accepted { anchor_seq }`；
    /// - 409 + 结构化拒收 code → 对应 `Rejected*` 变体（拒收是**结果**不是错误，
    ///   幂等重试会拿到 STALE_ANCHOR）；409 的其他 code（如 SESSION_CLAIMED）仍是错误；
    /// - 404/405 无结构化 NOT_FOUND → 旧 daemon 无此路由，返回
    ///   `CHECKPOINT_UNSUPPORTED` 结构化错误（app 侧 capability 探测点，
    ///   首个命中后应关断防探测风暴）。
    pub fn upload_checkpoint(
        &self,
        session_id: &str,
        checkpoint: &TerminalCheckpoint,
    ) -> AppResult<StoreCheckpointOutcome> {
        let body =
            serde_json::to_string(checkpoint).map_err(|error| AppError::from(error.to_string()))?;
        let response = self.request(
            "POST",
            &session_path(session_id, "/checkpoint"),
            true,
            Some(&body),
        )?;
        let (status, body) = split_http_response(&response)?;
        let structured_code = |body: &str| {
            serde_json::from_str::<serde_json::Value>(body)
                .ok()
                .and_then(|value| value.get("code")?.as_str().map(str::to_string))
        };
        match status {
            code if (200..300).contains(&code) => {
                let value: serde_json::Value = serde_json::from_str(body)
                    .map_err(|error| AppError::from(error.to_string()))?;
                let anchor_seq = value
                    .get("anchorSeq")
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| {
                        AppError::from("checkpoint upload response missing anchorSeq")
                    })?;
                Ok(StoreCheckpointOutcome::Accepted { anchor_seq })
            }
            409 => match structured_code(body).as_deref() {
                Some("STALE_ANCHOR") => Ok(StoreCheckpointOutcome::RejectedStaleAnchor),
                Some("ANCHOR_GAP") => Ok(StoreCheckpointOutcome::RejectedAnchorGap),
                Some("FUTURE_ANCHOR") => Ok(StoreCheckpointOutcome::RejectedFutureAnchor),
                Some("EPOCH_MISMATCH") => Ok(StoreCheckpointOutcome::RejectedEpochMismatch),
                Some("TOO_LARGE") => Ok(StoreCheckpointOutcome::RejectedTooLarge),
                // SESSION_CLAIMED 等其他 409：不是拒收裁决，按错误上抛。
                _ => Err(daemon_http_error(status, body)),
            },
            404 | 405 => {
                if structured_code(body).as_deref() == Some("NOT_FOUND") {
                    // 新 daemon 的会话不存在（与旧 daemon 的未知路由区分开）。
                    Err(AppError::NotFound(format!(
                        "session not found for checkpoint upload: {session_id}"
                    )))
                } else {
                    Err(AppError::coded(
                        "CHECKPOINT_UNSUPPORTED",
                        format!("daemon has no checkpoint endpoint (HTTP {status})"),
                    ))
                }
            }
            code => Err(daemon_http_error(code, body)),
        }
    }

    fn get_json<T>(&self, path: &str, authorize: bool) -> AppResult<T>
    where
        T: for<'de> Deserialize<'de>,
    {
        let response = self.request("GET", path, authorize, None)?;
        parse_json_response(&response)
    }

    fn post_empty<B>(&self, path: &str, authorize: bool, body: &B) -> AppResult<()>
    where
        B: Serialize,
    {
        let body =
            serde_json::to_string(body).map_err(|error| AppError::from(error.to_string()))?;
        self.request_empty("POST", path, authorize, Some(&body))
    }

    fn request_empty(
        &self,
        method: &str,
        path: &str,
        authorize: bool,
        body: Option<&str>,
    ) -> AppResult<()> {
        let response = self.request(method, path, authorize, body)?;
        let (status, body) = split_http_response(&response)?;
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        Ok(())
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        authorize: bool,
        body: Option<&str>,
    ) -> AppResult<String> {
        self.request_with_timeout(method, path, authorize, body, self.timeout)
    }

    /// 发起请求，read 阶段使用指定超时（create/kill 等 daemon 侧慢操作需要放宽）。
    /// connect / write 始终用短超时 `self.timeout`——连不上本机 daemon 就该 fail-fast。
    ///
    /// 优先复用池中的 keep-alive 连接；失联后只自动重试 GET/HEAD。
    /// 没收到响应不代表请求未执行，写入/提交等操作不能据此重放。
    fn request_with_timeout(
        &self,
        method: &str,
        path: &str,
        authorize: bool,
        body: Option<&str>,
        read_timeout: Duration,
    ) -> AppResult<String> {
        let addr: SocketAddr = self
            .addr
            .parse()
            .map_err(|error| AppError::from(format!("invalid daemon addr: {error}")))?;

        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\n",
            self.addr
        );
        if authorize {
            request.push_str(&format!("Authorization: Bearer {}\r\n", self.token));
            // 声明实例身份，供 daemon 的写权限租约裁决（docs/61 阶段 2）。
            // 老 daemon 忽略这个头；新 daemon 在无租约时也放行，双向兼容。
            request.push_str(&format!("X-CC-Panes-Instance: {}\r\n", self.instance_id));
        }
        if let Some(body) = body {
            request.push_str("Content-Type: application/json\r\n");
            request.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        request.push_str("\r\n");
        if let Some(body) = body {
            request.push_str(body);
        }

        let mut pooled = self.take_idle_connection();
        loop {
            let reused = pooled.is_some();
            let mut stream = match pooled.take() {
                Some(stream) => stream,
                None => TcpStream::connect_timeout(&addr, self.timeout).map_err(AppError::from)?,
            };
            stream
                .set_read_timeout(Some(read_timeout))
                .map_err(AppError::from)?;
            stream
                .set_write_timeout(Some(self.timeout))
                .map_err(AppError::from)?;

            match exchange_http(&mut stream, request.as_bytes()) {
                Ok(HttpExchange { response, reusable }) => {
                    if reusable {
                        self.return_idle_connection(stream);
                    }
                    return Ok(response);
                }
                // Even EOF before response headers can follow a successful PTY write.
                // Only read-only requests are safe to repeat without a daemon request ID.
                Err(ExchangeError::Stale(_)) if reused && matches!(method, "GET" | "HEAD") => {
                    continue;
                }
                Err(ExchangeError::Stale(error)) | Err(ExchangeError::Io(error)) => {
                    if !matches!(method, "GET" | "HEAD") {
                        return Err(AppError::coded(
                            "DAEMON_REQUEST_OUTCOME_UNKNOWN",
                            format!(
                                "The daemon request may already have been applied; its outcome is unknown and it was not retried. Check the session before sending it again. Transport error: {error}"
                            ),
                        ));
                    }
                    return Err(error);
                }
            }
        }
    }

    fn take_idle_connection(&self) -> Option<TcpStream> {
        self.pool
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop()
    }

    fn return_idle_connection(&self, stream: TcpStream) {
        let mut pool = self
            .pool
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if pool.len() < POOL_MAX_IDLE {
            pool.push(stream);
        }
    }

    #[cfg(test)]
    fn idle_connections(&self) -> usize {
        self.pool
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }
}

struct HttpExchange {
    /// 完整响应文本（状态行 + 头 + 已解码的 body），供 `split_http_response` 消费。
    response: String,
    /// 连接是否还能复用：有确定的 body 边界且对端没要求关闭。
    reusable: bool,
}

enum ExchangeError {
    /// Failed before receiving response bytes. The peer may still have applied the
    /// request (including after a partial write); this does not authorize replay.
    Stale(AppError),
    Io(AppError),
}

#[cfg(test)]
#[path = "daemon_client/retry_tests.rs"]
mod retry_tests;

/// 响应 body 的定界方式。
enum BodyFraming {
    ContentLength(usize),
    Chunked,
    /// 既无 Content-Length 也非 chunked：读到对端关闭为止（HTTP/1.0 风格）。
    UntilClose,
}

struct ResponseHead {
    framing: BodyFraming,
    connection_close: bool,
}

/// 按 RFC 9112 §6.3 规则 1：1xx / 204 / 304 响应没有 body，与是否带 Content-Length 无关。
/// hyper（daemon 侧 axum）给 204 既不发 Content-Length 也不发 Transfer-Encoding 并保持连接，
/// 若按「读到关闭」处理会一直等到读超时——write / resize / kill 全部报错。
fn status_has_no_body(status_line: &str) -> bool {
    let Some(code) = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
    else {
        return false;
    };
    (100..200).contains(&code) || code == 204 || code == 304
}

fn parse_response_head(head: &str) -> ResponseHead {
    let mut lines = head.lines();
    let status_line = lines.next().unwrap_or_default();
    let no_body = status_has_no_body(status_line);
    let mut framing = if no_body {
        BodyFraming::ContentLength(0)
    } else {
        BodyFraming::UntilClose
    };
    let mut connection_close = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            if let Ok(length) = value.parse::<usize>() {
                if !no_body {
                    framing = BodyFraming::ContentLength(length);
                }
            }
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            if !no_body {
                framing = BodyFraming::Chunked;
            }
        } else if name.eq_ignore_ascii_case("connection") && value.eq_ignore_ascii_case("close") {
            connection_close = true;
        }
    }
    ResponseHead {
        framing,
        connection_close,
    }
}

fn find_crlf(buffer: &[u8], pattern: &[u8]) -> Option<usize> {
    buffer
        .windows(pattern.len())
        .position(|window| window == pattern)
}

/// 发请求并按 HTTP/1.1 定界读完一个响应，不依赖对端关闭连接。
fn exchange_http(stream: &mut TcpStream, request: &[u8]) -> Result<HttpExchange, ExchangeError> {
    if let Err(error) = stream.write_all(request) {
        return Err(ExchangeError::Stale(AppError::from(error)));
    }

    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    // 1. 读到头部结束。
    let header_end = loop {
        if let Some(index) = find_crlf(&bytes, b"\r\n\r\n") {
            break index + 4;
        }
        match stream.read(&mut chunk) {
            Ok(0) if bytes.is_empty() => {
                return Err(ExchangeError::Stale(AppError::from(
                    "daemon closed the connection before responding",
                )));
            }
            Ok(0) => {
                return Err(ExchangeError::Io(AppError::from(
                    "invalid daemon HTTP response: truncated headers",
                )));
            }
            Ok(n) => bytes.extend_from_slice(&chunk[..n]),
            Err(error)
                if bytes.is_empty()
                    && matches!(
                        error.kind(),
                        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
                    ) =>
            {
                return Err(ExchangeError::Stale(AppError::from(error)));
            }
            Err(error) => return Err(ExchangeError::Io(AppError::from(error))),
        }
    };
    let head = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
    let parsed = parse_response_head(&head);
    let mut body = bytes.split_off(header_end);

    // 2. 按定界读 body。
    let reusable = match parsed.framing {
        BodyFraming::ContentLength(length) => {
            while body.len() < length {
                match stream.read(&mut chunk) {
                    Ok(0) => {
                        return Err(ExchangeError::Io(AppError::from(
                            "invalid daemon HTTP response: truncated body",
                        )))
                    }
                    Ok(n) => body.extend_from_slice(&chunk[..n]),
                    Err(error) => return Err(ExchangeError::Io(AppError::from(error))),
                }
            }
            body.truncate(length);
            !parsed.connection_close
        }
        BodyFraming::Chunked => {
            body = decode_chunked_body(stream, body).map_err(ExchangeError::Io)?;
            !parsed.connection_close
        }
        BodyFraming::UntilClose => {
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => body.extend_from_slice(&chunk[..n]),
                    Err(error)
                        if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
                            && !body.is_empty() =>
                    {
                        break;
                    }
                    Err(error) => return Err(ExchangeError::Io(AppError::from(error))),
                }
            }
            false
        }
    };

    let mut response = head;
    response.push_str(
        &String::from_utf8(body)
            .map_err(|error| ExchangeError::Io(AppError::from(error.to_string())))?,
    );
    Ok(HttpExchange { response, reusable })
}

/// 解码 chunked body；`buffered` 是读头部时顺带读进来的 body 前缀。
fn decode_chunked_body(stream: &mut TcpStream, mut buffered: Vec<u8>) -> AppResult<Vec<u8>> {
    let mut decoded = Vec::new();
    let mut chunk = [0_u8; 4096];
    // 保证缓冲里至少有 `needed` 字节，否则继续读。
    let mut fill = |buffered: &mut Vec<u8>, needed: usize| -> AppResult<()> {
        while buffered.len() < needed {
            match stream.read(&mut chunk) {
                Ok(0) => {
                    return Err(AppError::from(
                        "invalid daemon HTTP response: truncated chunked body",
                    ))
                }
                Ok(n) => buffered.extend_from_slice(&chunk[..n]),
                Err(error) => return Err(AppError::from(error)),
            }
        }
        Ok(())
    };
    loop {
        // chunk-size 行
        let line_end = loop {
            if let Some(index) = find_crlf(&buffered, b"\r\n") {
                break index;
            }
            let needed = buffered.len() + 1;
            fill(&mut buffered, needed)?;
        };
        let size_text = String::from_utf8_lossy(&buffered[..line_end]).into_owned();
        let size_hex = size_text.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_hex, 16).map_err(|_| {
            AppError::from(format!(
                "invalid daemon HTTP response: bad chunk size {size_hex:?}"
            ))
        })?;
        buffered.drain(..line_end + 2);
        if size == 0 {
            // 可选 trailer 直到空行。
            loop {
                fill(&mut buffered, 2)?;
                if buffered.starts_with(b"\r\n") {
                    break;
                }
                let line_end = loop {
                    if let Some(index) = find_crlf(&buffered, b"\r\n") {
                        break index;
                    }
                    let needed = buffered.len() + 1;
                    fill(&mut buffered, needed)?;
                };
                buffered.drain(..line_end + 2);
            }
            return Ok(decoded);
        }
        fill(&mut buffered, size + 2)?;
        decoded.extend_from_slice(&buffered[..size]);
        buffered.drain(..size + 2);
    }
}

fn session_path(session_id: &str, suffix: &str) -> String {
    format!(
        "/api/sessions/{}{}",
        urlencoding::encode(session_id),
        suffix
    )
}

fn parse_json_response<T>(response: &str) -> AppResult<T>
where
    T: for<'de> Deserialize<'de>,
{
    let (status, body) = split_http_response(response)?;
    if !(200..300).contains(&status) {
        return Err(daemon_http_error(status, body));
    }
    serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))
}

/// daemon 因反序列化失败拒收请求（枚举新增变体但 daemon 二进制没重建）。
///
/// axum 对 body 反序列化失败返回 422，serde 的错误文本里带 `unknown variant`。
/// 这条在 CLI 工具（`CliTool`）新增变体时必踩：`tauri dev` **不重建** daemon，
/// `binaries/` 里躺着的是历史构建，新变体在 daemon 侧是未知枚举值。
/// 原始报错只有一句 `HTTP 422: ...unknown variant`，看不出该去重建什么。
///
/// **有意不收窄到 `cliTool`**：本函数服务所有 daemon 请求，评审曾建议加上
/// "错误文本必须同时提到 cliTool" 以免误报。但 unknown variant 型 422 的成因
/// 只有一个——app 发出了 daemon 的 serde 枚举不认识的值，即 daemon 比 app 旧。
/// 这对 `LaunchRuntime`、`TerminalBufferMode` 等任何枚举都成立，给出的修复动作
/// 也完全相同。收窄到 cliTool 反而会让这个守卫在下一个新增枚举上失效，
/// 而那正是它存在的意义。故提示语只说"枚举值"，不指名 CLI。
fn stale_daemon_hint(status: u16, body: &str) -> Option<String> {
    if status != 422 || !body.contains("unknown variant") {
        return None;
    }
    // 修复指引按构建环境区分：dev 下 daemon 是手工拷进 binaries/ 的，重建即可；
    // 安装版的 daemon 随安装包分发，用户侧的正解是升级应用而不是自己编译。
    let remedy = if cfg!(debug_assertions) {
        "需 `cargo build -p cc-panes-daemon` 并把新 exe 拷到 <target-dir>/debug/binaries/，\
         再杀掉旧 daemon 重启。注意 `tauri dev` 不会重建 external binaries。"
    } else {
        "请退出应用（含托盘）让 daemon 一并退出后重新启动；若仍复现，说明安装包内的 \
         daemon 与主程序版本不一致，需要重新安装/升级。"
    };
    Some(format!(
        "daemon 二进制过旧，无法识别本次请求中的枚举值（{body}）。{remedy}"
    ))
}

fn daemon_http_error(status: u16, body: &str) -> AppError {
    if let Some(hint) = stale_daemon_hint(status, body) {
        return AppError::coded("DAEMON_BINARY_STALE", hint);
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        let code = value.get("code").and_then(serde_json::Value::as_str);
        let message = value.get("message").and_then(serde_json::Value::as_str);
        if let (Some(code), Some(message)) = (code, message) {
            let params = value
                .get("params")
                .and_then(serde_json::Value::as_object)
                .map(|params| {
                    params
                        .iter()
                        .filter_map(|(key, value)| {
                            value.as_str().map(|value| (key.clone(), value.to_string()))
                        })
                        .collect::<std::collections::HashMap<_, _>>()
                });
            return match params {
                Some(params) => AppError::coded_with_params(code, message, params),
                None => AppError::coded(code, message),
            };
        }
    }
    AppError::from(format!("daemon request failed with HTTP {status}: {body}"))
}

fn split_http_response(response: &str) -> AppResult<(u16, &str)> {
    let (head, body): (&str, &str) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| AppError::from("invalid daemon HTTP response"))?;
    let status_line = head
        .lines()
        .next()
        .ok_or_else(|| AppError::from("missing daemon HTTP status line"))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| AppError::from("missing daemon HTTP status code"))?
        .parse::<u16>()
        .map_err(|error| AppError::from(format!("invalid daemon HTTP status code: {error}")))?;
    Ok((status, body))
}

/// 创建请求体：核心请求 + app 的资源目录（daemon 进程拿不到 Tauri 资源目录，docs/110 批 1）。
/// 旧 daemon 不认 `sidecarResourceDir`，按未知字段忽略。
fn create_session_body(
    request: &CreateSessionRequest,
    resource_dir: Option<std::path::PathBuf>,
) -> AppResult<String> {
    let mut value =
        serde_json::to_value(request).map_err(|error| AppError::from(error.to_string()))?;
    if let (Some(dir), Some(object)) = (resource_dir, value.as_object_mut()) {
        object.insert(
            "sidecarResourceDir".to_string(),
            serde_json::Value::String(dir.to_string_lossy().into_owned()),
        );
    }
    serde_json::to_string(&value).map_err(|error| AppError::from(error.to_string()))
}

#[cfg(test)]
#[path = "daemon_client_tests.rs"]
mod tests;
