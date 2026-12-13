//! 脱敏网关（隐私开关 `redactGateway`，docs/117）。
//!
//! 开启后，用 API key 账号启动的本机 Claude Code / Codex 会话，请求先到本机网关：
//! 网关把请求体里的密钥类内容换成确定性占位符，再转发给原上游；响应逐块原样透传。
//!
//! - **宿主 = PTY 所在的进程**：daemon 模式下 `create_session` 跑在 daemon 里，网关就在 daemon
//!   里起；关掉窗口会话还在，网关也还在。in-process / web 模式同理跟着会话走。
//! - 懒启动：第一次有会话需要时才监听 `127.0.0.1:<随机端口>`。
//! - 路由 token → 原上游的映射只在本进程内存里，不落盘、不进日志。
//! - 鉴权头原样透传，网关不读也不存。

pub mod body;
pub mod key_file;
pub mod plan;
pub mod rules;
mod server;

pub use plan::{
    apply_gateway_base_url, no_proxy_with_loopback, plan_gateway_route, upstream_proxy,
    GatewayRoutePlan, ANTHROPIC_DEFAULT_BASE_URL, OPENAI_DEFAULT_BASE_URL, PREVIEW_GATEWAY_URL,
};

use crate::utils::error::{AppError, AppResult};
use parking_lot::{Mutex, RwLock};
use rules::{RedactionHit, Redactor};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// 启动失败（网关起不来 / 上游或代理不可用）的错误码。前端走现有启动失败提示。
pub const REDACT_GATEWAY_UNAVAILABLE: &str = "REDACT_GATEWAY_UNAVAILABLE";

/// 一个会话是否经脱敏网关（前端「未脱敏」标记据此三态显示）。
///
/// `Unknown`：读不到权威答案（旧 daemon 没这条路由、请求失败、后端不掌握该会话），
/// 前端不得把它当成「未路由」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum RedactionRouteStatus {
    Routed { stats: RedactionStats },
    NotRouted,
    Unknown,
}

/// 一个会话的脱敏统计。只有计数，不含原文。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactionStats {
    /// 不同密钥的个数（同一个密钥在多次请求里反复出现只算一次）。
    pub distinct: u64,
    /// 按种类的不同密钥个数。
    pub by_kind: BTreeMap<String, u64>,
    /// 累计替换次数（每次请求都会带上完整历史，所以会远大于 `distinct`）。
    pub replacements: u64,
    /// 经过网关的请求数。
    pub requests: u64,
    /// 格式无法识别、原样转发的请求数。
    pub passthrough: u64,
}

#[derive(Default)]
struct StatsAcc {
    seen: HashMap<&'static str, HashSet<String>>,
    replacements: u64,
    requests: u64,
    passthrough: u64,
}

impl StatsAcc {
    fn snapshot(&self) -> RedactionStats {
        let by_kind: BTreeMap<String, u64> = self
            .seen
            .iter()
            .map(|(kind, set)| (kind.to_string(), set.len() as u64))
            .collect();
        RedactionStats {
            distinct: by_kind.values().sum(),
            by_kind,
            replacements: self.replacements,
            requests: self.requests,
            passthrough: self.passthrough,
        }
    }
}

struct Route {
    upstream: String,
    client: reqwest::Client,
    stats: Mutex<StatsAcc>,
}

impl Route {
    fn record(&self, hits: &[RedactionHit], passthrough: bool) {
        let mut stats = self.stats.lock();
        stats.requests += 1;
        if passthrough {
            stats.passthrough += 1;
        }
        stats.replacements += hits.len() as u64;
        for hit in hits {
            stats
                .seen
                .entry(hit.kind)
                .or_default()
                .insert(hit.fingerprint.clone());
        }
    }
}

/// 一次注册的结果：给 CLI 的 base URL（含路由 token）。`Debug` 不打印 token。
pub struct RouteHandle {
    pub token: String,
    pub base_url: String,
}

impl std::fmt::Debug for RouteHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RouteHandle(<redacted>)")
    }
}

struct ServerState {
    port: u16,
    alive: Arc<AtomicBool>,
}

/// 出站客户端缓存键：(代理地址, NO_PROXY)。
type ClientKey = (Option<String>, Option<String>);

/// 共享路由键：(上游, 代理地址, NO_PROXY)。
type SharedRouteKey = (String, Option<String>, Option<String>);

struct Shared {
    routes: RwLock<HashMap<String, Arc<Route>>>,
    sessions: RwLock<HashMap<String, String>>,
    /// 第一次登记路由时定下（持久化密钥优先，见 [`RedactGateway::use_key_file`]），之后不变。
    redactor: OnceLock<Redactor>,
    clients: Mutex<HashMap<ClientKey, reqwest::Client>>,
}

impl Shared {
    fn route(&self, token: &str) -> Option<Arc<Route>> {
        self.routes.read().get(token).cloned()
    }

    fn redactor(&self) -> &Redactor {
        self.redactor.get_or_init(Redactor::random)
    }
}

/// 本进程的脱敏网关。
pub struct RedactGateway {
    shared: Arc<Shared>,
    server: Mutex<Option<ServerState>>,
    /// 不随会话撤销的路由（Agent Chat），按上游 + 代理去重复用。
    shared_routes: Mutex<HashMap<SharedRouteKey, String>>,
}

impl Default for RedactGateway {
    fn default() -> Self {
        Self::new()
    }
}

fn unavailable(message: String) -> AppError {
    AppError::coded(REDACT_GATEWAY_UNAVAILABLE, message)
}

fn random_token() -> String {
    use rand::RngCore;
    let mut bytes = [0_u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl RedactGateway {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                routes: RwLock::new(HashMap::new()),
                sessions: RwLock::new(HashMap::new()),
                redactor: OnceLock::new(),
                clients: Mutex::new(HashMap::new()),
            }),
            server: Mutex::new(None),
            shared_routes: Mutex::new(HashMap::new()),
        }
    }

    /// 进程级单例：会话在哪个进程，网关就在哪个进程。
    pub fn global() -> &'static RedactGateway {
        static GLOBAL: OnceLock<RedactGateway> = OnceLock::new();
        GLOBAL.get_or_init(RedactGateway::new)
    }

    /// 用数据目录里的持久化指纹密钥（只在第一次生效）。读写失败退回进程内随机密钥并记日志。
    pub fn use_key_file(&self, path: &std::path::Path) {
        if self.shared.redactor.get().is_some() {
            return;
        }
        let redactor = match key_file::load_or_create(path) {
            Ok(key) => Redactor::new(key),
            Err(error) => {
                tracing::warn!(error = %error, "[redact-gateway] key file unavailable; using an in-memory key");
                Redactor::random()
            }
        };
        let _ = self.shared.redactor.set(redactor);
    }

    /// 网关是否在监听。
    pub fn is_running(&self) -> bool {
        self.server
            .lock()
            .as_ref()
            .is_some_and(|state| state.alive.load(Ordering::SeqCst))
    }

    fn ensure_running(&self) -> AppResult<u16> {
        let mut server = self.server.lock();
        if let Some(state) = server.as_ref() {
            if state.alive.load(Ordering::SeqCst) {
                return Ok(state.port);
            }
            tracing::warn!("[redact-gateway] listener died; starting a new one");
        }
        let (port, alive) = server::spawn(self.shared.clone())
            .map_err(|error| unavailable(format!("redact gateway failed to start: {error}")))?;
        tracing::info!(port, "[redact-gateway] listening on loopback");
        *server = Some(ServerState { port, alive });
        Ok(port)
    }

    fn client_for(
        &self,
        proxy: Option<&str>,
        no_proxy: Option<&str>,
    ) -> AppResult<reqwest::Client> {
        let key: ClientKey = (proxy.map(str::to_string), no_proxy.map(str::to_string));
        if let Some(client) = self.shared.clients.lock().get(&key) {
            return Ok(client.clone());
        }
        let mut builder = reqwest::Client::builder()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            // 3xx 原样交回 CLI：跟随跨域跳转会把 x-api-key 带过去，302 还会把 POST 改成 GET。
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(30))
            .pool_idle_timeout(Duration::from_secs(90));
        builder = match proxy {
            Some(url) => {
                let proxy = reqwest::Proxy::all(url)
                    .map_err(|error| {
                        unavailable(format!(
                            "redact gateway cannot use the configured proxy: {error}"
                        ))
                    })?
                    .no_proxy(no_proxy.and_then(reqwest::NoProxy::from_string));
                builder.proxy(proxy)
            }
            None => builder.no_proxy(),
        };
        let client = builder
            .build()
            .map_err(|error| unavailable(format!("redact gateway HTTP client failed: {error}")))?;
        self.shared.clients.lock().insert(key, client.clone());
        Ok(client)
    }

    /// 为一次启动登记路由：确保网关在跑，返回给 CLI 的 base URL。任何一步失败都返回
    /// [`REDACT_GATEWAY_UNAVAILABLE`]——调用方必须拒绝启动，不能悄悄直连。
    pub fn register_route(
        &self,
        upstream: &str,
        proxy: Option<&str>,
        no_proxy: Option<&str>,
    ) -> AppResult<RouteHandle> {
        let parsed = url::Url::parse(upstream.trim())
            .map_err(|error| unavailable(format!("upstream base URL is invalid: {error}")))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(unavailable(format!(
                "upstream scheme '{}' is not supported by the redact gateway",
                parsed.scheme()
            )));
        }
        let client = self.client_for(proxy, no_proxy)?;
        let port = self.ensure_running()?;
        let token = random_token();
        let route = Route {
            upstream: upstream.trim().trim_end_matches('/').to_string(),
            client,
            stats: Mutex::new(StatsAcc::default()),
        };
        self.shared
            .routes
            .write()
            .insert(token.clone(), Arc::new(route));
        Ok(RouteHandle {
            base_url: format!("http://127.0.0.1:{port}/{token}"),
            token,
        })
    }

    /// 登记一条**不随会话撤销**的路由：同一 (上游, 代理, NO_PROXY) 复用同一条。
    /// Agent Chat 用——聊天会话结束时回调不到这一层，每次启动都新登记会让路由只增不减。
    pub fn register_shared_route(
        &self,
        upstream: &str,
        proxy: Option<&str>,
        no_proxy: Option<&str>,
    ) -> AppResult<RouteHandle> {
        let key: SharedRouteKey = (
            upstream.trim().trim_end_matches('/').to_string(),
            proxy.map(str::to_string),
            no_proxy.map(str::to_string),
        );
        let mut shared_routes = self.shared_routes.lock();
        if let Some(token) = shared_routes.get(&key) {
            if self.shared.routes.read().contains_key(token) {
                let port = self.ensure_running()?;
                return Ok(RouteHandle {
                    base_url: format!("http://127.0.0.1:{port}/{token}"),
                    token: token.clone(),
                });
            }
        }
        let handle = self.register_route(upstream, proxy, no_proxy)?;
        shared_routes.insert(key, handle.token.clone());
        Ok(handle)
    }

    /// 会话 id 生成后把路由挂到会话上（统计按会话查）。
    pub fn bind_session(&self, token: &str, session_id: &str) {
        if self.shared.routes.read().contains_key(token) {
            self.shared
                .sessions
                .write()
                .insert(session_id.to_string(), token.to_string());
        }
    }

    /// 撤掉一个路由（连同挂在它上面的会话映射）。
    pub fn release_route(&self, token: &str) {
        self.shared.routes.write().remove(token);
        self.shared
            .sessions
            .write()
            .retain(|_, bound| bound.as_str() != token);
    }

    /// 会话结束：撤路由、丢统计。不是经网关的会话时什么也不做（也不会启动网关）。
    pub fn release_session(&self, session_id: &str) {
        let token = self.shared.sessions.write().remove(session_id);
        if let Some(token) = token {
            self.shared.routes.write().remove(&token);
        }
    }

    /// 某个会话的统计；不经网关的会话返回 `None`。
    pub fn session_stats(&self, session_id: &str) -> Option<RedactionStats> {
        let token = self.shared.sessions.read().get(session_id).cloned()?;
        let route = self.shared.route(&token)?;
        let snapshot = route.stats.lock().snapshot();
        Some(snapshot)
    }
}

#[cfg(test)]
mod tests;
