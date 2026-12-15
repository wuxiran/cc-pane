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
mod tests {
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;

    use crate::models::CliTool;
    use crate::models::TerminalBufferMode;
    use crate::services::terminal_service::SessionStatus;

    use super::*;

    #[test]
    fn legacy_daemon_status_without_binary_identity_remains_readable() {
        let status: TerminalDaemonStatus = serde_json::from_str(
            r#"{
            "status":"ok", "version":"0.1.0", "pid":42,
            "addr":"127.0.0.1:1", "startedAt":2000, "sessionCount":0
        }"#,
        )
        .unwrap();
        assert_eq!(status.binary_sha256, None);
    }

    #[test]
    fn flow_diagnostics_are_read_from_the_daemon_not_the_desktop() {
        let flow = crate::services::terminal_output_flow::OutputFlowGate::new();
        let body = serde_json::to_string(&flow.diagnostics("session-1")).unwrap();
        let (addr, rx) = spawn_response_server(http_json_response("200 OK", &body));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret");
        let diagnostics = client
            .get_terminal_flow_diagnostics("session-1")
            .unwrap()
            .unwrap();
        assert_eq!(diagnostics.session_id, "session-1");
        assert_eq!(diagnostics.in_flight_bytes, 0);
        assert!(rx
            .recv()
            .unwrap()
            .starts_with("GET /api/sessions/session-1/output-flow HTTP/1.1"));
    }

    #[test]
    fn flow_diagnostics_missing_on_legacy_daemon_are_unavailable() {
        let (addr, _rx) = spawn_response_server(http_json_response("404 Not Found", "{}"));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret");
        assert!(client
            .get_terminal_flow_diagnostics("session-1")
            .unwrap()
            .is_none());
    }

    /// 单连接上连续服务 `responses.len()` 个请求（HTTP/1.1 keep-alive），用于验证连接复用。
    fn spawn_keepalive_server(responses: Vec<String>) -> (SocketAddr, mpsc::Receiver<usize>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept client");
            let mut served = 0;
            let mut pending = Vec::new();
            let mut chunk = [0_u8; 1024];
            for response in responses {
                // 读完一个请求头（测试请求无 body）。
                while find_crlf(&pending, b"\r\n\r\n").is_none() {
                    let n = stream.read(&mut chunk).expect("read request");
                    if n == 0 {
                        return;
                    }
                    pending.extend_from_slice(&chunk[..n]);
                }
                let end = find_crlf(&pending, b"\r\n\r\n").unwrap() + 4;
                pending.drain(..end);
                stream
                    .write_all(response.as_bytes())
                    .expect("write response");
                served += 1;
                tx.send(served).ok();
            }
        });
        (addr, rx)
    }

    #[test]
    fn sequential_requests_reuse_one_keepalive_connection() {
        let flow = crate::services::terminal_output_flow::OutputFlowGate::new();
        let body = serde_json::to_string(&flow.diagnostics("session-1")).unwrap();
        let (addr, rx) = spawn_keepalive_server(vec![
            http_json_response("200 OK", &body),
            http_json_response("200 OK", &body),
        ]);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret");

        assert!(client.get_terminal_flow_diagnostics("session-1").is_ok());
        assert_eq!(
            client.idle_connections(),
            1,
            "connection goes back to the pool"
        );
        assert!(client.get_terminal_flow_diagnostics("session-1").is_ok());

        // 同一条连接上服务了两个请求：accept 只发生一次，served 计数到 2。
        assert_eq!(rx.recv().unwrap(), 1);
        assert_eq!(rx.recv().unwrap(), 2);
    }

    #[test]
    fn headerless_204_is_framed_as_empty_and_keeps_the_connection() {
        // hyper 的 204 没有 Content-Length / Transfer-Encoding，连接保持打开。
        // 回归：按「读到关闭」处理会卡到读超时，write/resize/kill 全部失败。
        let flow = crate::services::terminal_output_flow::OutputFlowGate::new();
        let body = serde_json::to_string(&flow.diagnostics("session-1")).unwrap();
        let (addr, rx) = spawn_keepalive_server(vec![
            "HTTP/1.1 204 No Content\r\ndate: Sun, 12 Oct 2026 00:00:00 GMT\r\n\r\n".to_string(),
            http_json_response("200 OK", &body),
        ]);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret");

        let started = std::time::Instant::now();
        client
            .write_session("session-1", "x")
            .expect("204 without framing headers must not wait for close");
        assert!(
            started.elapsed() < Duration::from_millis(1500),
            "must not block until read timeout: {:?}",
            started.elapsed()
        );
        assert_eq!(
            client.idle_connections(),
            1,
            "204 connection goes back to the pool"
        );
        assert!(client.get_terminal_flow_diagnostics("session-1").is_ok());
        assert_eq!(rx.recv().unwrap(), 1);
        assert_eq!(rx.recv().unwrap(), 2);
    }

    #[test]
    fn stale_pooled_connection_is_retried_on_a_fresh_one() {
        // 第一台服务器只服务一个请求然后关闭连接（模拟 daemon 回收 keep-alive）。
        let (addr, _rx) = spawn_response_server(http_json_response("404 Not Found", "{}"));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret");
        assert!(client
            .get_terminal_flow_diagnostics("session-1")
            .unwrap()
            .is_none());
        assert_eq!(client.idle_connections(), 1);
        // 等对端关闭落到客户端。
        thread::sleep(Duration::from_millis(50));

        // 第二台服务器在同一地址上接管：客户端先用池中的死连接失败，再换新连接成功。
        let listener = TcpListener::bind(addr).expect("rebind test server");
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept client");
            let mut chunk = [0_u8; 1024];
            let mut pending = Vec::new();
            while find_crlf(&pending, b"\r\n\r\n").is_none() {
                let n = stream.read(&mut chunk).expect("read request");
                if n == 0 {
                    return;
                }
                pending.extend_from_slice(&chunk[..n]);
            }
            stream
                .write_all(http_json_response("404 Not Found", "{}").as_bytes())
                .expect("write response");
        });
        assert!(client
            .get_terminal_flow_diagnostics("session-1")
            .unwrap()
            .is_none());
    }

    #[test]
    fn chunked_responses_are_decoded_and_keep_the_connection() {
        let flow = crate::services::terminal_output_flow::OutputFlowGate::new();
        flow.note_sent(Some(7));
        let body = serde_json::to_string(&flow.diagnostics("session-1")).unwrap();
        let (first, second) = body.split_at(20);
        let chunked = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            first.len(),
            first,
            second.len(),
            second
        );
        let (addr, _rx) = spawn_keepalive_server(vec![chunked]);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret");
        let diagnostics = client
            .get_terminal_flow_diagnostics("session-1")
            .unwrap()
            .unwrap();
        assert_eq!(diagnostics.in_flight_bytes, 7);
        assert_eq!(client.idle_connections(), 1);
    }

    #[test]
    fn responses_without_framing_are_read_to_close_and_not_pooled() {
        let flow = crate::services::terminal_output_flow::OutputFlowGate::new();
        let body = serde_json::to_string(&flow.diagnostics("session-1")).unwrap();
        let (addr, _rx) = spawn_response_server(format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{body}"
        ));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret");
        assert!(client
            .get_terminal_flow_diagnostics("session-1")
            .unwrap()
            .is_some());
        assert_eq!(client.idle_connections(), 0);
    }

    /// 「未脱敏」三态的来源：daemon 明确答 null 才是未路由，旧 daemon 的 404 是答不了。
    #[test]
    fn redaction_route_distinguishes_not_routed_from_unsupported() {
        let (addr, _rx) = spawn_response_server(http_json_response("200 OK", "null"));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret");
        assert_eq!(client.get_redaction_route("pty-1").unwrap(), Some(None));

        let (addr, _rx) = spawn_response_server(empty_response("404 Not Found"));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret");
        assert_eq!(client.get_redaction_route("pty-1").unwrap(), None);

        let body = r#"{"distinct":1,"byKind":{"openai_key":1},"replacements":2,"requests":1,"passthrough":0}"#;
        let (addr, _rx) = spawn_response_server(http_json_response("200 OK", body));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret");
        let stats = client
            .get_redaction_route("pty-1")
            .unwrap()
            .flatten()
            .unwrap();
        assert_eq!(stats.distinct, 1);
    }

    #[test]
    fn redaction_route_status_wire_format() {
        use crate::services::redact_gateway::{RedactionRouteStatus, RedactionStats};
        assert_eq!(
            serde_json::to_value(RedactionRouteStatus::NotRouted).unwrap(),
            serde_json::json!({ "status": "notRouted" })
        );
        assert_eq!(
            serde_json::to_value(RedactionRouteStatus::Unknown).unwrap(),
            serde_json::json!({ "status": "unknown" })
        );
        let routed = serde_json::to_value(RedactionRouteStatus::Routed {
            stats: RedactionStats::default(),
        })
        .unwrap();
        assert_eq!(routed["status"], "routed");
        assert_eq!(routed["stats"]["distinct"], 0);
    }

    fn http_json_response(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        )
    }

    fn empty_response(status: &str) -> String {
        format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n")
    }

    fn spawn_response_server(response: String) -> (SocketAddr, mpsc::Receiver<String>) {
        spawn_response_server_with_delay(response, Duration::ZERO)
    }

    /// 读完请求后先 sleep 再写响应，用于模拟 daemon 侧慢操作。
    fn spawn_response_server_with_delay(
        response: String,
        delay: Duration,
    ) -> (SocketAddr, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept client");
            let mut request_bytes = Vec::new();
            let mut chunk = [0_u8; 1024];
            let mut header_end = None;
            while header_end.is_none() {
                let n = stream.read(&mut chunk).expect("read request");
                if n == 0 {
                    break;
                }
                request_bytes.extend_from_slice(&chunk[..n]);
                header_end = request_bytes
                    .windows(4)
                    .position(|window| window == b"\r\n\r\n")
                    .map(|index| index + 4);
            }
            if let Some(header_end) = header_end {
                let headers = String::from_utf8_lossy(&request_bytes[..header_end]);
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                let body_read = request_bytes.len().saturating_sub(header_end);
                let mut remaining = content_length.saturating_sub(body_read);
                while remaining > 0 {
                    let n = stream.read(&mut chunk).expect("read request body");
                    if n == 0 {
                        break;
                    }
                    request_bytes.extend_from_slice(&chunk[..n]);
                    remaining = remaining.saturating_sub(n);
                }
            }
            let request = String::from_utf8(request_bytes).expect("utf8 request");
            tx.send(request).ok();
            if !delay.is_zero() {
                thread::sleep(delay);
            }
            stream
                .write_all(response.as_bytes())
                .expect("write response");
        });
        (addr, rx)
    }

    fn test_create_request() -> CreateSessionRequest {
        CreateSessionRequest {
            launch_cwd: None,
            launch_id: Some("launch-1".to_string()),
            project_path: "/repo".to_string(),
            cols: 100,
            rows: 40,
            workspace_name: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: Default::default(),
            launch_profile_id: None,
            workspace_path: None,
            workspace_snapshot_id: None,
            origin_layout_id: None,
            origin_tab_id: None,
            origin_terminal_pane_id: None,
            expected_saved_session_id: None,
            launch_claude: false,
            cli_tool: CliTool::None,
            resume_id: None,
            skip_mcp: false,
            append_system_prompt: None,
            initial_prompt: Some("inspect".to_string()),
            yolo_mode: None,
            adapter_options: None,
            extra_env: None,
            ssh: None,
            wsl: None,
        }
    }

    #[test]
    fn reads_daemon_client_from_manifest_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let manifest_path = dir.path().join("daemon-manifest.json");
        std::fs::write(
            &manifest_path,
            r#"{"addr":"127.0.0.1:1234","token":"abc","pid":42,"startedAt":100}"#,
        )
        .expect("write manifest");

        let client = TerminalDaemonClient::from_manifest_path(&manifest_path).expect("client");

        assert_eq!(client.addr, "127.0.0.1:1234");
        assert_eq!(client.token, "abc");
    }

    #[test]
    fn websocket_urls_keep_process_connection_id_when_lease_identity_is_shared() {
        // 随附 web 服务共用桌面的租约身份，但 WS 连接身份必须仍是本进程的：
        // 否则桌面上报的 hidden 集合会连带掐断 web 的订阅（手机端冻结）。
        let client = TerminalDaemonClient::new("127.0.0.1:1234", "a b").with_instance_id("inst a");
        let own = urlencoding::encode(app_instance_id()).into_owned();

        assert_eq!(
            client.websocket_url("session/1"),
            format!("ws://127.0.0.1:1234/ws/session%2F1?token=a%20b&instanceId={own}")
        );
        assert!(client
            .websocket_control_url("web")
            .ends_with(&format!("&instanceId={own}")));
        assert_eq!(client.instance_id(), "inst a");
    }

    #[test]
    fn sends_temporary_provider_secrets_to_daemon() {
        let response = http_json_response("204 No Content", "");
        let (addr, rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        let supported = client
            .set_temporary_provider_secrets(&HashMap::from([(
                "p1/account/default/key".to_string(),
                "sk-pushed".to_string(),
            )]))
            .expect("provider secrets accepted");

        assert!(supported);
        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("POST /api/provider-secrets/temporary "));
        assert!(request.contains("Authorization: Bearer secret"));
        assert!(request.contains("\"p1/account/default/key\":\"sk-pushed\""));
    }

    #[test]
    fn orchestrator_snapshot_is_fetched_with_auth_and_absent_on_legacy_daemons() {
        let body = r#"{"protocol":1,"host":{"role":"none","lifecycle":"stopped"}}"#;
        let (addr, rx) = spawn_response_server(http_json_response("200 OK", body));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        let snapshot = client
            .orchestrator_snapshot()
            .expect("snapshot")
            .expect("present");
        assert_eq!(snapshot["host"]["role"], "none");
        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("GET /api/orchestrator/snapshot "));
        assert!(request.contains("Authorization: Bearer secret"));

        // 旧 daemon 没有这条路由：不是错误，只是没有可补播的东西。
        let (addr, _rx) = spawn_response_server(http_json_response("404 Not Found", "{}"));
        let legacy = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        assert_eq!(
            legacy.orchestrator_snapshot().expect("legacy answers"),
            None
        );

        let (addr, _rx) = spawn_response_server(http_json_response(
            "401 Unauthorized",
            r#"{"error":"bad token"}"#,
        ));
        let rejected = TerminalDaemonClient::new(addr.to_string(), "wrong")
            .with_timeout(Duration::from_secs(1));
        assert!(rejected.orchestrator_snapshot().is_err());
    }

    #[test]
    fn legacy_daemon_without_provider_secret_route_is_reported_as_unsupported() {
        let response = http_json_response("404 Not Found", "");
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        let supported = client
            .set_temporary_provider_secrets(&HashMap::new())
            .expect("legacy daemon answers");

        assert!(!supported);
    }

    #[test]
    fn sends_temporary_ssh_password_to_daemon() {
        let response = http_json_response("204 No Content", "");
        let (addr, rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        client
            .set_temporary_ssh_password("machine-1", "temporary-secret")
            .expect("temporary password accepted");

        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("POST /api/ssh-credentials/temporary "));
        assert!(request.contains("Authorization: Bearer secret"));
        assert!(request.contains("\"machineId\":\"machine-1\""));
        assert!(request.contains("\"password\":\"temporary-secret\""));
    }

    // ===== checkpoint 上传（M3b-2）=====

    fn test_checkpoint_payload() -> TerminalCheckpoint {
        TerminalCheckpoint {
            checkpoint_epoch: 7,
            anchor_seq: 5,
            snapshot_ansi: "PHOTO".to_string(),
            buffer_mode: TerminalBufferMode::Normal,
            cols: 80,
            rows: 24,
            checkpointed_at_ms: 1,
        }
    }

    #[test]
    fn upload_checkpoint_maps_accepted_response() {
        let response = http_json_response("200 OK", r#"{"accepted":true,"anchorSeq":5}"#);
        let (addr, rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        let outcome = client
            .upload_checkpoint("s1", &test_checkpoint_payload())
            .expect("upload outcome");
        assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 5 });

        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("POST /api/sessions/s1/checkpoint "));
        assert!(request.contains("\"anchorSeq\":5"));
    }

    #[test]
    fn upload_checkpoint_maps_structured_409_to_rejection_not_error() {
        let response = http_json_response("409 Conflict", r#"{"code":"STALE_ANCHOR"}"#);
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        let outcome = client
            .upload_checkpoint("s1", &test_checkpoint_payload())
            .expect("rejection is an outcome, not an error");
        assert_eq!(outcome, StoreCheckpointOutcome::RejectedStaleAnchor);
    }

    /// SESSION_CLAIMED 等其他 409 不是拒收裁决：必须按错误上抛，不能被
    /// 误映射成 stale（只读镜像会以为「照片只是旧了」而继续重拍）。
    #[test]
    fn upload_checkpoint_keeps_claim_conflict_as_error() {
        let response = http_json_response(
            "409 Conflict",
            r#"{"code":"SESSION_CLAIMED","message":"held","owner":"inst-b"}"#,
        );
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        let error = client
            .upload_checkpoint("s1", &test_checkpoint_payload())
            .expect_err("claim conflict must stay an error");
        assert_eq!(error.code(), Some("SESSION_CLAIMED"));
    }

    /// 旧 daemon 无此路由：错误必须可区分（capability 探测点，前端首个命中后关断）。
    #[test]
    fn upload_checkpoint_flags_missing_route_as_unsupported() {
        let response = http_json_response("404 Not Found", r#"{"message":"no route"}"#);
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        let error = client
            .upload_checkpoint("s1", &test_checkpoint_payload())
            .expect_err("missing route must error");
        assert_eq!(error.code(), Some("CHECKPOINT_UNSUPPORTED"));
    }

    /// 新 daemon 的结构化 NOT_FOUND = 会话真不存在，与旧 daemon 缺路由区分开。
    #[test]
    fn upload_checkpoint_distinguishes_session_not_found_from_missing_route() {
        let response = http_json_response(
            "404 Not Found",
            r#"{"code":"NOT_FOUND","message":"Session not found"}"#,
        );
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        let error = client
            .upload_checkpoint("s1", &test_checkpoint_payload())
            .expect_err("missing session must error");
        assert!(matches!(error, AppError::NotFound(_)));
    }

    // ===== recovery-snapshot 读链（M3b-3）=====
    //
    // 分级与 upload 侧同款：结构化 NOT_FOUND = 会话真没了（Ok(None)，正常事件）；
    // 无 code 的 404/405 = 旧 daemon 缺路由（CHECKPOINT_UNSUPPORTED，能力关断）。
    // 两者搞混的后果不对称——把「会话没了」错判成「能力不支持」会让 app 对
    // **所有**会话永久关掉 checkpoint 恢复，退回全量重放。

    #[test]
    fn paired_web_recovery_preserves_exact_string_epochs_and_resize_history() {
        let response = http_json_response(
            "200 OK",
            r#"{"checkpoint":{"checkpointEpoch":"18446744073709551615","anchorSeq":5,"snapshotAnsi":"PHOTO","bufferMode":"normal","cols":80,"rows":24,"checkpointedAtMs":1},"delta":"TAIL","bufferMode":"normal","endSeq":9,"checkpointEpoch":"18446744073709551615","deltaGeometry":{"cols":80,"rows":24},"deltaResizes":[{"offset":2,"cols":93,"rows":26}]}"#,
        );
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "fixture");
        let snapshot = client.web_recovery_snapshot("s").unwrap().unwrap();
        assert_eq!(snapshot.checkpoint_epoch, u64::MAX);
        assert_eq!(snapshot.checkpoint.unwrap().checkpoint_epoch, u64::MAX);
        assert_eq!(snapshot.delta, "TAIL");
        assert_eq!(snapshot.delta_geometry.unwrap().cols, 80);
        assert_eq!(snapshot.delta_resizes[0].cols, 93);
    }

    #[test]
    fn recovery_snapshot_parses_checkpoint_and_delta() {
        let response = http_json_response(
            "200 OK",
            r#"{"checkpoint":{"checkpointEpoch":7,"anchorSeq":5,"snapshotAnsi":"PHOTO","bufferMode":"normal","cols":80,"rows":24,"checkpointedAtMs":1},"delta":"TAIL","bufferMode":"normal","endSeq":9,"checkpointEpoch":7}"#,
        );
        let (addr, rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        let snapshot = client
            .get_session_recovery_snapshot("s1")
            .expect("recovery snapshot")
            .expect("present snapshot");

        let checkpoint = snapshot.checkpoint.expect("checkpoint present");
        assert_eq!(checkpoint.snapshot_ansi, "PHOTO");
        assert_eq!(checkpoint.anchor_seq, 5);
        assert_eq!(snapshot.delta, "TAIL");
        assert_eq!(snapshot.end_seq, 9);
        assert_eq!(snapshot.checkpoint_epoch, 7);

        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("GET /api/sessions/s1/recovery-snapshot "));
    }

    /// 无照片的会话：checkpoint 缺省为 null，delta 是全窗口——消费方只有一个形状。
    #[test]
    fn recovery_snapshot_tolerates_absent_checkpoint() {
        let response = http_json_response(
            "200 OK",
            r#"{"delta":"FULL","bufferMode":"normal","endSeq":3,"checkpointEpoch":0}"#,
        );
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        let snapshot = client
            .get_session_recovery_snapshot("s1")
            .expect("recovery snapshot")
            .expect("present snapshot");

        assert!(snapshot.checkpoint.is_none());
        assert_eq!(snapshot.delta, "FULL");
    }

    #[test]
    fn recovery_snapshot_structured_not_found_is_ok_none() {
        let response = http_json_response(
            "404 Not Found",
            r#"{"code":"NOT_FOUND","message":"Session not found"}"#,
        );
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        assert!(client
            .get_session_recovery_snapshot("gone")
            .expect("missing session is not an error")
            .is_none());
    }

    #[test]
    fn recovery_snapshot_bare_404_flags_missing_route_as_unsupported() {
        let response = http_json_response("404 Not Found", r#"{"message":"no route"}"#);
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        let error = client
            .get_session_recovery_snapshot("s1")
            .expect_err("missing route must error");
        assert_eq!(error.code(), Some("CHECKPOINT_UNSUPPORTED"));
    }

    /// 旧 daemon 也可能把未知路由回成 405（路由表里有路径、没这个方法）。
    #[test]
    fn recovery_snapshot_405_flags_missing_route_as_unsupported() {
        let response = http_json_response("405 Method Not Allowed", r#"{"message":"nope"}"#);
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        let error = client
            .get_session_recovery_snapshot("s1")
            .expect_err("missing route must error");
        assert_eq!(error.code(), Some("CHECKPOINT_UNSUPPORTED"));
    }

    // ===== 写权限租约（docs/61 阶段 2）=====

    #[test]
    fn authorized_requests_declare_instance_identity() {
        let response = http_json_response("204 No Content", "");
        let (addr, rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_instance_id("inst-a")
            .with_timeout(Duration::from_secs(1));

        let _ = client.write_session("s1", "hi");

        let request = rx.recv().expect("captured request");
        assert!(request.contains("X-CC-Panes-Instance: inst-a"));
    }

    #[test]
    fn claim_returns_false_when_held_by_another_instance() {
        let response = http_json_response(
            "409 Conflict",
            r#"{"code":"SESSION_CLAIMED","owner":"inst-b"}"#,
        );
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_instance_id("inst-a")
            .with_timeout(Duration::from_secs(1));

        assert!(!client.claim_session("s1", None).expect("claim result"));
    }

    /// 老 daemon 没有 claim 路由。拒绝写入只会让功能倒退，所以 404 视为"允许"。
    #[test]
    fn claim_treats_missing_route_as_granted() {
        let response = http_json_response("404 Not Found", r#"{"code":"NOT_FOUND"}"#);
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_instance_id("inst-a")
            .with_timeout(Duration::from_secs(1));

        assert!(client.claim_session("s1", None).expect("claim result"));
    }

    #[test]
    fn claim_returns_false_when_new_daemon_reports_missing_session() {
        let response = http_json_response(
            "404 Not Found",
            r#"{"code":"SESSION_NOT_FOUND","message":"session does not exist"}"#,
        );
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_instance_id("inst-a")
            .with_timeout(Duration::from_secs(1));

        assert!(!client.claim_session("s1", None).expect("claim result"));
    }

    /// 续租需要区分「会话没了」与「被别人持有」：前者不能当丢租上报。
    #[test]
    fn claim_outcome_distinguishes_vanished_session_from_foreign_owner() {
        let gone = http_json_response(
            "404 Not Found",
            r#"{"code":"SESSION_NOT_FOUND","message":"session does not exist"}"#,
        );
        let (addr, _rx) = spawn_response_server(gone);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_instance_id("inst-a")
            .with_timeout(Duration::from_secs(1));
        assert_eq!(
            client.claim_session_outcome("s1", None).expect("outcome"),
            ClaimOutcome::SessionGone
        );

        let held = http_json_response(
            "409 Conflict",
            r#"{"code":"SESSION_CLAIMED","owner":"inst-b"}"#,
        );
        let (addr, _rx) = spawn_response_server(held);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_instance_id("inst-a")
            .with_timeout(Duration::from_secs(1));
        assert_eq!(
            client.claim_session_outcome("s1", None).expect("outcome"),
            ClaimOutcome::HeldByOther
        );
    }

    #[test]
    fn claim_sends_instance_id_and_ttl() {
        let response = http_json_response(
            "200 OK",
            r#"{"sessionId":"s1","owner":"inst-a","granted":true}"#,
        );
        let (addr, rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_instance_id("inst-a")
            .with_timeout(Duration::from_secs(1));

        assert!(client.claim_session("s1", Some(45_000)).expect("claim"));

        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("POST /api/sessions/s1/claim HTTP/1.1"));
        assert!(request.contains(r#""appInstanceId":"inst-a""#));
        assert!(request.contains(r#""ttlMs":45000"#));
    }

    #[test]
    fn force_claim_sends_force_flag_and_accepts_forced_grant() {
        let response = http_json_response(
            "200 OK",
            r#"{"sessionId":"s1","owner":"inst-a","granted":true,"forced":true,"previousOwner":"inst-b"}"#,
        );
        let (addr, rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_instance_id("inst-a")
            .with_timeout(Duration::from_secs(1));

        assert!(client.force_claim_session("s1").expect("force claim"));

        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("POST /api/sessions/s1/claim HTTP/1.1"));
        assert!(request.contains(r#""appInstanceId":"inst-a""#));
        assert!(request.contains(r#""force":true"#));
    }

    /// 普通 claim/续租的请求体不得带 force（旧 daemon 忽略也无妨，但续租绝不能变成抢占）。
    #[test]
    fn normal_claim_never_sends_force_flag() {
        let response = http_json_response(
            "200 OK",
            r#"{"sessionId":"s1","owner":"inst-a","granted":true}"#,
        );
        let (addr, rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_instance_id("inst-a")
            .with_timeout(Duration::from_secs(1));

        assert!(client.claim_session("s1", None).expect("claim"));
        let request = rx.recv().expect("captured request");
        assert!(!request.contains("force"), "{request}");
    }

    /// 旧 daemon 忽略 force、按普通 claim 回 409：必须明确报不支持，不能静默返回 false/true。
    #[test]
    fn force_claim_conflict_means_daemon_lacks_force_support() {
        let response = http_json_response(
            "409 Conflict",
            r#"{"code":"SESSION_CLAIMED","owner":"inst-b"}"#,
        );
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_instance_id("inst-a")
            .with_timeout(Duration::from_secs(1));

        let error = client
            .force_claim_session("s1")
            .expect_err("legacy daemon must surface an explicit error");
        assert_eq!(error.code(), Some(FORCE_CLAIM_UNSUPPORTED));
    }

    #[test]
    fn force_claim_returns_false_for_missing_session() {
        let response = http_json_response(
            "404 Not Found",
            r#"{"code":"SESSION_NOT_FOUND","message":"gone"}"#,
        );
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_instance_id("inst-a")
            .with_timeout(Duration::from_secs(1));

        assert!(!client.force_claim_session("s1").expect("force claim"));
    }

    /// 旧 daemon 在对侧租约已过期时按普通 claim 批准：写权限真的拿到了，照常成功。
    #[test]
    fn force_claim_accepts_legacy_grant_without_forced_marker() {
        let response = http_json_response(
            "200 OK",
            r#"{"sessionId":"s1","owner":"inst-a","granted":true}"#,
        );
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_instance_id("inst-a")
            .with_timeout(Duration::from_secs(1));

        assert!(client.force_claim_session("s1").expect("force claim"));
    }

    #[test]
    fn app_instance_id_is_stable_within_process() {
        assert_eq!(app_instance_id(), app_instance_id());
        assert!(app_instance_id().starts_with("app-"));
    }

    #[test]
    fn status_sends_bearer_token_and_parses_response() {
        let body = r#"{"status":"ok","version":"0.1.0","pid":7,"addr":"127.0.0.1:1","startedAt":10,"sessionCount":0}"#;
        let response = http_json_response("200 OK", body);
        let (addr, rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        let status = client.status().expect("daemon status");

        assert_eq!(status.status, "ok");
        assert_eq!(status.pid, 7);
        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("GET /api/daemon/status HTTP/1.1"));
        assert!(request.contains("Authorization: Bearer secret"));
    }

    #[test]
    fn idle_shutdown_uses_a_separate_authenticated_route_and_requires_explicit_acceptance() {
        for (status, body, expected) in [
            ("200 OK", r#"{"accepted":true}"#, Some(true)),
            ("200 OK", r#"{"accepted":false}"#, Some(false)),
            ("200 OK", "{}", None),
            ("404 Not Found", "{}", None),
        ] {
            let (addr, rx) = spawn_response_server(http_json_response(status, body));
            let client =
                TerminalDaemonClient::new(addr.to_string(), "secret").with_instance_id("desktop-a");
            assert_eq!(client.shutdown_if_idle().ok(), expected);
            let request = rx.recv().unwrap();
            assert!(request.starts_with("POST /api/daemon/shutdown-if-idle HTTP/1.1"));
            assert!(request.contains("Authorization: Bearer secret"));
            assert!(request.contains("X-CC-Panes-Instance: desktop-a"));
        }
    }

    #[test]
    fn health_does_not_send_bearer_token() {
        let response = http_json_response("200 OK", r#"{"status":"ok"}"#);
        let (addr, rx) = spawn_response_server(response.to_string());
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        client.health().expect("daemon health");

        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("GET /api/health HTTP/1.1"));
        assert!(!request.contains("Authorization: Bearer"));
    }

    #[test]
    fn non_success_status_returns_error() {
        let response =
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 24\r\n\r\n{\"code\":\"UNAUTHORIZED\"}";
        let result: AppResult<TerminalDaemonStatus> = parse_json_response(response);

        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("HTTP 401"));
    }

    #[test]
    fn stale_daemon_hint_only_fires_on_unknown_variant_422() {
        let body = r#"{"error":"Failed to deserialize the JSON body into the target type: cliTool: unknown variant `deepseek`"}"#;
        let hint = stale_daemon_hint(422, body).expect("422 + unknown variant should hint");
        assert!(hint.contains("daemon 二进制过旧"));
        // 修复指引按构建环境分叉；测试跑在 debug 下走重建分支
        #[cfg(debug_assertions)]
        assert!(hint.contains("cargo build -p cc-panes-daemon"));
        #[cfg(not(debug_assertions))]
        assert!(hint.contains("重新安装"));

        // 非 CLI 的枚举同样命中——这是有意的，成因与修复动作完全一致
        assert!(
            stale_daemon_hint(422, r#"{"error":"runtimeKind: unknown variant `podman`"}"#)
                .is_some()
        );

        // 其它 422（字段缺失等）不该被误报成二进制过旧
        assert!(stale_daemon_hint(422, r#"{"error":"missing field `cols`"}"#).is_none());
        // 其它状态码即使含同样文本也不命中
        assert!(stale_daemon_hint(400, body).is_none());
    }

    #[test]
    fn daemon_http_error_surfaces_stale_binary_code() {
        let error = daemon_http_error(
            422,
            r#"{"error":"cliTool: unknown variant `deepseek`, expected one of ..."#,
        );
        assert!(error.to_string().contains("daemon 二进制过旧"));
    }

    #[test]
    fn create_session_posts_json_body_and_parses_session_id() {
        let response = http_json_response("201 Created", r#"{"sessionId":"session-1"}"#);
        let (addr, rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        let session_id = client
            .create_session(test_create_request())
            .expect("create session");

        assert_eq!(session_id, "session-1");
        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("POST /api/sessions HTTP/1.1"));
        assert!(request.contains("Authorization: Bearer secret"));
        assert!(request.contains("Content-Type: application/json"));
        assert!(request.contains(r#""projectPath":"/repo""#));
        assert!(request.contains(r#""initialPrompt":"inspect""#));
    }

    #[test]
    fn create_session_body_carries_app_resource_dir_only_when_known() {
        let without = create_session_body(&test_create_request(), None).unwrap();
        assert!(!without.contains("sidecarResourceDir"));
        let with = create_session_body(
            &test_create_request(),
            Some(std::path::PathBuf::from(
                "/Applications/CC-Panes.app/Contents/Resources",
            )),
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&with).unwrap();
        assert_eq!(
            value["sidecarResourceDir"],
            "/Applications/CC-Panes.app/Contents/Resources"
        );
        assert_eq!(value["projectPath"], "/repo");
    }

    #[test]
    fn create_session_reports_daemon_reuse_of_a_replacement_session() {
        let response = http_json_response(
            "201 Created",
            r#"{"sessionId":"replacement-1","reusedExisting":true}"#,
        );
        let (addr, _rx) = spawn_response_server(response);
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        let mut request = test_create_request();
        request.expected_saved_session_id = Some("missing-session".to_string());

        let outcome = client
            .create_session_with_outcome(request)
            .expect("create session outcome");

        assert_eq!(outcome.session_id, "replacement-1");
        assert!(outcome.reused_existing);
    }

    #[test]
    fn create_session_distinguishes_missing_and_explicit_null_resolved_model() {
        let mut request = test_create_request();
        request.model_id = Some("requested-model".to_string());
        let response = http_json_response("201 Created", r#"{"sessionId":"legacy"}"#);
        let (addr, _) = spawn_response_server(response);
        let legacy = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1))
            .create_session_with_outcome(request.clone())
            .expect("legacy response");
        assert_eq!(legacy.resolved_model_id.as_deref(), Some("requested-model"));

        let response = http_json_response(
            "201 Created",
            r#"{"sessionId":"native","resolvedModelId":null}"#,
        );
        let (addr, _) = spawn_response_server(response);
        let native = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1))
            .create_session_with_outcome(request)
            .expect("explicit null response");
        assert_eq!(native.resolved_model_id, None);
    }

    #[test]
    fn create_session_parses_resolved_account_and_tolerates_older_daemons() {
        let mut request = test_create_request();
        request.provider_account_id = Some("requested-account".to_string());
        let response = http_json_response("201 Created", r#"{"sessionId":"legacy"}"#);
        let (addr, _) = spawn_response_server(response);
        let legacy = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1))
            .create_session_with_outcome(request.clone())
            .expect("legacy response");
        assert_eq!(legacy.resolved_account_id, None);
        assert_eq!(legacy.resolved_provider_id, None);

        let response = http_json_response(
            "201 Created",
            r#"{"sessionId":"current","resolvedAccountId":"work","resolvedProviderId":"provider-a"}"#,
        );
        let (addr, _) = spawn_response_server(response);
        let current = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1))
            .create_session_with_outcome(request)
            .expect("current response");
        assert_eq!(current.resolved_account_id.as_deref(), Some("work"));
        assert_eq!(current.resolved_provider_id.as_deref(), Some("provider-a"));
    }

    #[test]
    fn create_session_survives_slow_daemon_response() {
        let response = http_json_response("201 Created", r#"{"sessionId":"session-slow"}"#);
        let (addr, _rx) = spawn_response_server_with_delay(response, Duration::from_millis(600));
        // 短超时 200ms 但 create 走独立的 5s 长超时，慢响应不该被掐断
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_millis(200))
            .with_create_timeout(Duration::from_secs(5));

        let session_id = client
            .create_session(test_create_request())
            .expect("create session survives slow response");

        assert_eq!(session_id, "session-slow");
    }

    #[test]
    fn kill_survives_slow_daemon_response() {
        let response = empty_response("204 No Content");
        let (addr, _rx) = spawn_response_server_with_delay(response, Duration::from_millis(600));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_millis(200))
            .with_kill_timeout(Duration::from_secs(5));

        client
            .kill_session("session-1")
            .expect("kill survives slow response");
    }

    #[test]
    fn health_still_times_out_fast() {
        let response = http_json_response("200 OK", r#"{"status":"ok"}"#);
        let (addr, _rx) = spawn_response_server_with_delay(response, Duration::from_millis(600));
        // health 走短超时：慢 daemon 必须 fail-fast，不能被 create 的长超时污染
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_millis(200))
            .with_create_timeout(Duration::from_secs(5));

        assert!(client.health().is_err());
    }

    #[test]
    fn write_submit_resize_and_kill_use_rest_paths() {
        type RestCase = (
            Box<dyn FnOnce(TerminalDaemonClient) -> AppResult<()>>,
            &'static str,
            &'static str,
        );
        let cases: Vec<RestCase> = vec![
            (
                Box::new(|client| client.write_session("session A", "abc")),
                "POST /api/sessions/session%20A/write HTTP/1.1",
                r#""data":"abc""#,
            ),
            (
                Box::new(|client| client.submit_text_to_session("session-1", "run")),
                "POST /api/sessions/session-1/submit HTTP/1.1",
                r#""text":"run""#,
            ),
            (
                Box::new(|client| client.resize_session("session-1", 120, 32)),
                "POST /api/sessions/session-1/resize HTTP/1.1",
                r#""cols":120"#,
            ),
            (
                Box::new(|client| client.kill_session("session-1")),
                "DELETE /api/sessions/session-1?reason=unknown HTTP/1.1",
                "",
            ),
            (
                Box::new(|client| {
                    client.kill_session_with_reason("session-1", KillReason::OrphanReclaim)
                }),
                "DELETE /api/sessions/session-1?reason=orphan-reclaim HTTP/1.1",
                "",
            ),
        ];

        for (operation, expected_start, expected_body) in cases {
            let (addr, rx) = spawn_response_server(empty_response("204 No Content"));
            let client = TerminalDaemonClient::new(addr.to_string(), "secret")
                .with_timeout(Duration::from_secs(1));

            operation(client).expect("operation");

            let request = rx.recv().expect("captured request");
            assert!(request.starts_with(expected_start), "{request}");
            assert!(request.contains("Authorization: Bearer secret"));
            if !expected_body.is_empty() {
                assert!(request.contains(expected_body), "{request}");
            }
        }
    }

    #[test]
    fn list_status_output_and_snapshot_parse_terminal_payloads() {
        let status_body = r#"[{"sessionId":"session-1","status":"idle","lastOutputAt":10,"pid":42,"updatedAt":20}]"#;
        let (addr, _) = spawn_response_server(http_json_response("200 OK", status_body));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        let sessions = client.list_sessions().expect("list sessions");
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].status, SessionStatus::Idle);

        let status_body = r#"{"sessionId":"session-1","status":"exited","lastOutputAt":10,"pid":42,"exitCode":7,"updatedAt":20}"#;
        let (addr, _) = spawn_response_server(http_json_response("200 OK", status_body));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        let status = client
            .get_session_status("session-1")
            .expect("session status")
            .expect("status exists");
        assert_eq!(status.status, SessionStatus::Exited);
        assert_eq!(status.exit_code, Some(7));

        let output_body = r#"{"sessionId":"session-1","lines":["ready"]}"#;
        let (addr, rx) = spawn_response_server(http_json_response("200 OK", output_body));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        let output = client
            .get_session_output("session-1", 50)
            .expect("session output");
        assert_eq!(output.lines, vec!["ready"]);
        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("GET /api/sessions/session-1/output?lines=50 HTTP/1.1"));

        let snapshot_body = r#"{"data":"\u001b[2J","bufferMode":"normal"}"#;
        let (addr, _) = spawn_response_server(http_json_response("200 OK", snapshot_body));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        let snapshot = client
            .get_session_replay_snapshot("session-1")
            .expect("snapshot")
            .expect("some snapshot");
        assert_eq!(snapshot.buffer_mode, TerminalBufferMode::Normal);
    }

    #[test]
    fn issue64_output_retention_proof_round_trips_daemon_transport() {
        let body = r#"{"sessionId":"retained","lines":["final"],"exited":true,"retained":true}"#;
        let (addr, _rx) = spawn_response_server(http_json_response("200 OK", body));
        let client = TerminalDaemonClient::new(addr.to_string(), "fixture")
            .with_timeout(Duration::from_secs(1));
        let output = client.get_session_output("retained", 1).unwrap();
        assert_eq!((output.exited, output.retained), (Some(true), Some(true)));
        assert_eq!(output.lines, ["final"]);
    }

    #[test]
    fn find_session_id_by_launch_id_parses_and_maps_404_to_none() {
        // 命中：返回 sessionId。
        let (addr, rx) =
            spawn_response_server(http_json_response("200 OK", r#"{"sessionId":"sess-9"}"#));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        let found = client
            .find_session_id_by_launch_id("launch-9")
            .expect("lookup");
        assert_eq!(found, Some("sess-9".to_string()));
        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("GET /api/sessions-by-launch/launch-9 HTTP/1.1"));
        assert!(request.contains("Authorization: Bearer secret"));

        // 未命中：404 → None，非错误。
        let (addr, _) = spawn_response_server(http_json_response(
            "404 Not Found",
            r#"{"code":"NOT_FOUND"}"#,
        ));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        assert_eq!(
            client
                .find_session_id_by_launch_id("missing")
                .expect("lookup"),
            None
        );

        // 空 launch_id 直接 None，不发请求。
        let client = TerminalDaemonClient::new("127.0.0.1:1", "secret");
        assert_eq!(
            client.find_session_id_by_launch_id("  ").expect("lookup"),
            None
        );
    }

    #[test]
    fn apply_hook_status_posts_status_and_tolerates_404() {
        let (addr, rx) = spawn_response_server(empty_response("204 No Content"));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        client
            .apply_hook_status("sess-1", SessionStatus::ToolRunning)
            .expect("apply status");

        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("POST /api/sessions/sess-1/hook-status HTTP/1.1"));
        assert!(request.contains("Authorization: Bearer secret"));
        assert!(request.contains(r#""status":"toolRunning""#));

        // 会话已退出 → 404，仍视作成功（尽力而为）。
        let (addr, _) = spawn_response_server(http_json_response(
            "404 Not Found",
            r#"{"code":"NOT_FOUND"}"#,
        ));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        client
            .apply_hook_status("gone", SessionStatus::Idle)
            .expect("404 tolerated");
    }

    #[test]
    fn set_resource_policy_parses_status_and_maps_old_daemon_404_to_unsupported() {
        use crate::models::PolicyOutcomeKind;
        let policy = SessionResourcePolicy {
            lower_priority: true,
            cpu_weight: None,
            eco_qos: true,
            memory_notify_bytes: None,
        };

        // 新 daemon：200 + 状态体
        let (addr, rx) = spawn_response_server(http_json_response(
            "200 OK",
            r#"{"outcome":"degraded","reason":"eco qos: 1/3 processes failed","lowerPriority":true,"ecoQos":true}"#,
        ));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        let status = client
            .set_resource_policy("sess-1", &policy)
            .expect("status");
        assert_eq!(status.outcome, PolicyOutcomeKind::Degraded);
        assert_eq!(
            status.reason.as_deref(),
            Some("eco qos: 1/3 processes failed")
        );
        assert!(status.eco_qos);
        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("POST /api/sessions/sess-1/resource-policy HTTP/1.1"));
        assert!(request.contains("Authorization: Bearer secret"));
        assert!(request.contains(r#""ecoQos":true"#));

        // 旧 daemon：axum 对未知路由回裸 404 → Unsupported("daemon too old")
        let (addr, _) = spawn_response_server(empty_response("404 Not Found"));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        let status = client
            .set_resource_policy("sess-1", &policy)
            .expect("old daemon tolerated");
        assert_eq!(status.outcome, PolicyOutcomeKind::Unsupported);
        assert!(status.reason.as_deref().unwrap().contains("daemon too old"));

        // 新 daemon、会话已退出：结构化 NOT_FOUND
        let (addr, _) = spawn_response_server(http_json_response(
            "404 Not Found",
            r#"{"code":"NOT_FOUND","message":"Session not found"}"#,
        ));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        let status = client
            .set_resource_policy("gone", &policy)
            .expect("404 tolerated");
        assert_eq!(status.outcome, PolicyOutcomeKind::Unsupported);
        assert_eq!(status.reason.as_deref(), Some("session not found"));
    }

    #[test]
    fn clear_job_memory_warning_reads_cleared_flag_and_tolerates_old_daemon() {
        let (addr, rx) = spawn_response_server(http_json_response("200 OK", r#"{"cleared":true}"#));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        assert!(client.clear_job_memory_warning("sess-1").expect("cleared"));
        let request = rx.recv().expect("captured request");
        assert!(request.starts_with("POST /api/sessions/sess-1/job-memory-warning/clear HTTP/1.1"));
        assert!(request.contains("Authorization: Bearer secret"));

        // 旧 daemon：裸 404 → Ok(false)，不报错。
        let (addr, _) = spawn_response_server(empty_response("404 Not Found"));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));
        assert!(!client
            .clear_job_memory_warning("sess-1")
            .expect("old daemon tolerated"));
    }
    #[test]
    fn missing_snapshot_maps_to_none() {
        let (addr, _) = spawn_response_server(http_json_response(
            "404 Not Found",
            r#"{"code":"NOT_FOUND","message":"Session not found"}"#,
        ));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        let snapshot = client
            .get_session_replay_snapshot("missing")
            .expect("snapshot result");

        assert!(snapshot.is_none());
    }
}
