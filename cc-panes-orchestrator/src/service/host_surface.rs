//! 宿主差异的三个端口（docs/123 §8.4.1，S8b-0「接缝」）：
//!
//! - [`HostSurfacePolicy`]：某个 MCP 工具 / REST 路由在本宿主上怎么处理——本地执行、
//!   转发给桌面、还是「尚未进 daemon 宿主」。
//! - [`Admission`]：工具调用与 REST 请求进门（daemon 的 `InflightGate`）。
//! - [`UiToolHost`]（规格里叫 `DesktopToolHost`，见下）：「桌面执行」工具（集合 D）的函数体。
//!
//! 桌面的实现全部行为中性：[`AllLocal`]、[`AlwaysAdmit`]，以及 src-tauri 的
//! `LocalDesktopTools`（今天的函数体原样）。daemon 的实现在 S8b-1 / S8b-3。
//!
//! **命名**：`AppState` 的字段类型不得含 `Desktop*` 标识符（护栏
//! `app_state_holds_no_desktop_types`），所以规格里的 `DesktopToolHost` 在代码里叫
//! [`UiToolHost`]（与 S7 的 `uiCall` 同词）；集合常量仍叫 [`DESKTOP_OWNED_TOOLS`]。
use super::*;
use rmcp::handler::server::common::FromContextPart;
use rmcp::handler::server::tool::ToolCallContext;

// ============ 错误码与正文（§8.4.2「错误正文」，逐字约定） ============

/// 工具 / 路由在本宿主上还没开放（daemon 宿主）。与 daemon 占位监听的
/// `listener::NOT_YET_IN_DAEMON_HOST` 同码。
pub const NOT_YET_IN_DAEMON_HOST: &str = "NOT_YET_IN_DAEMON_HOST";
/// 宿主交接 / 关停中，闸门关着（可重试）。与 daemon 占位监听的 503 同码。
pub const ORCHESTRATOR_HANDOVER: &str = "ORCHESTRATOR_HANDOVER";
/// 桌面不在（转发类工具）。与 S7 `UiError` 的码相同。
pub const DESKTOP_NOT_RUNNING: &str = "DESKTOP_NOT_RUNNING";

const NOT_YET_TOOL_MESSAGE: &str = "the daemon is the orchestration host but this tool has not moved into it yet (route B); switch orchestrator.host to desktop to use it";
const NOT_YET_ROUTE_MESSAGE: &str = "the daemon is the orchestration host but this route has not moved into it yet (route B); switch orchestrator.host to desktop to use it";
const HANDOVER_MESSAGE: &str =
    "the orchestration host is handing over or shutting down; retry shortly";

/// 「尚未开放」：码与解除它的分片（`S8b-2` / `S9` / `S11`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unavailable {
    pub code: &'static str,
    pub lifted_by: &'static str,
}

impl Unavailable {
    /// `NOT_YET_IN_DAEMON_HOST`，由 `lifted_by` 解除。
    pub const fn not_yet(lifted_by: &'static str) -> Self {
        Self {
            code: NOT_YET_IN_DAEMON_HOST,
            lifted_by,
        }
    }

    /// Storage failure is not a migration phase. The catalog stays available.
    pub const fn memory_storage() -> Self {
        Self {
            code: "MEMORY_STORAGE_UNAVAILABLE",
            lifted_by: "memory.db",
        }
    }

    /// MCP 工具的 `isError` 正文。
    pub fn tool_error_text(&self, tool: &str) -> String {
        if *self == Self::memory_storage() {
            return serde_json::json!({
                "code": self.code, "tool": tool, "retryable": false,
                "message": "Persistent memory storage is unavailable. No changes were saved. Check the memory database path and start a new host term.",
            }).to_string();
        }
        serde_json::json!({
            "code": self.code,
            "retryable": false,
            "tool": tool,
            "liftedBy": self.lifted_by,
            "message": NOT_YET_TOOL_MESSAGE,
        })
        .to_string()
    }

    /// REST 的 503 正文。
    pub fn route_error_body(&self, path: &str) -> serde_json::Value {
        serde_json::json!({
            "code": self.code,
            "retryable": false,
            "path": path,
            "liftedBy": self.lifted_by,
            "message": NOT_YET_ROUTE_MESSAGE,
        })
    }
}

/// 闸门关着时 MCP 工具的 `isError` 正文。
pub fn handover_tool_error_text(tool: &str) -> String {
    serde_json::json!({
        "code": ORCHESTRATOR_HANDOVER,
        "retryable": true,
        "tool": tool,
        "message": HANDOVER_MESSAGE,
    })
    .to_string()
}

/// 闸门关着时 REST 的 503 正文（与 daemon 占位监听同形）。
pub fn handover_route_error_body() -> serde_json::Value {
    serde_json::json!({
        "code": ORCHESTRATOR_HANDOVER,
        "retryable": true,
        "message": HANDOVER_MESSAGE,
    })
}

// ============ HostSurfacePolicy ============

/// 某个 MCP 工具在本宿主上的处理方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolDisposition {
    /// 在本进程执行（走 `tool_router`）。
    Local,
    /// 不进路由，直接交给 [`UiToolHost`]（daemon：经握手转发桌面）。
    ForwardToDesktop,
    /// 直接回 `isError`，不进门、不进路由。
    Unavailable(Unavailable),
}

/// 某条 REST 路由（或挂载点）在本宿主上的处理方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteDisposition {
    Local,
    /// 直接回 503，不进门、不进 handler。
    Unavailable(Unavailable),
}

/// 工具面策略（§8.4.1）。只作用于调用，**不改目录**：`tools/list` 与策略无关。
pub trait HostSurfacePolicy: Send + Sync {
    fn for_tool(&self, name: &str) -> ToolDisposition;
    /// `path` 是路由模板（`/api/task-status/{task_id}`）或挂载前缀（`/mcp`）。
    fn for_route(&self, method: &Method, path: &str) -> RouteDisposition;
    /// 对一切工具与路由都回 `Local`（桌面）。为真时 [`HostSurface`] 走快路径，根本不问策略；
    /// 默认假，所以 daemon 的策略不会被误跳过。
    fn is_passthrough(&self) -> bool {
        false
    }
}

/// 桌面的策略：一切本地执行（今天的行为）。
#[derive(Debug, Default, Clone, Copy)]
pub struct AllLocal;

impl HostSurfacePolicy for AllLocal {
    fn for_tool(&self, _name: &str) -> ToolDisposition {
        ToolDisposition::Local
    }

    fn for_route(&self, _method: &Method, _path: &str) -> RouteDisposition {
        RouteDisposition::Local
    }

    fn is_passthrough(&self) -> bool {
        true
    }
}

// ============ Admission ============

/// 进门种类：`Exempt` 的调用不计入排空（长轮询、在桌面执行的转发调用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmissionKind {
    Write,
    Exempt,
    /// A desktop-owned call forwarded to the desktop. Refused once the gate closes
    /// (retryable `ORCHESTRATOR_HANDOVER`) and counted in drain: tearing the term
    /// down cancels a pending forward mid-side-effect, and the caller's retry would
    /// repeat it.
    Forwarded,
    /// A forwarded call that may wait long for a reply ([`FORWARDED_WAIT_TOOLS`]):
    /// refused once the gate closes, but not counted, so it cannot hold every
    /// drain to its deadline.
    ForwardedWait,
}

/// 进门凭证：drop 即离开。桌面的凭证什么也不持有。
pub struct AdmissionGuard {
    _held: Option<Box<dyn Send + Sync>>,
}

impl AdmissionGuard {
    /// 不持有任何东西的凭证（恒放行的宿主、豁免的调用）。
    pub fn unheld() -> Self {
        Self { _held: None }
    }

    /// 持有宿主自己的 guard（daemon：`InflightGate` 的在途计数），drop 时一并释放。
    pub fn holding<T: Send + Sync + 'static>(guard: T) -> Self {
        Self {
            _held: Some(Box::new(guard)),
        }
    }
}

/// 进门端口（§8.4.1）：`None` = 闸门关着，调用方回 `ORCHESTRATOR_HANDOVER`。
pub trait Admission: Send + Sync {
    fn enter(&self, kind: AdmissionKind) -> Option<AdmissionGuard>;
    /// 恒放行、凭证不持有任何东西（桌面）。为真时 [`HostSurface`] 走快路径，根本不进门；默认假。
    fn is_passthrough(&self) -> bool {
        false
    }
}

/// 桌面：恒放行（今天没有闸门）。
#[derive(Debug, Default, Clone, Copy)]
pub struct AlwaysAdmit;

impl Admission for AlwaysAdmit {
    fn enter(&self, _kind: AdmissionKind) -> Option<AdmissionGuard> {
        Some(AdmissionGuard::unheld())
    }

    fn is_passthrough(&self) -> bool {
        true
    }
}

// ============ HostSurface：两个端口 + 构造时算好的快路径 ============

/// `AppState` 上的策略与进门端口。两者都是 passthrough（桌面的 [`AllLocal`] +
/// [`AlwaysAdmit`]）时，[`HostSurface::new`] 记下一个 `bool`：之后每次工具调用与 REST
/// 请求只多一次分支，不分配、不调 trait、不查表。字段私有、只能经 `new` 换端口，所以这个
/// `bool` 不会与端口不一致。
#[derive(Clone)]
pub struct HostSurface {
    policy: Arc<dyn HostSurfacePolicy>,
    admission: Arc<dyn Admission>,
    passthrough: bool,
}

impl HostSurface {
    pub fn new(policy: Arc<dyn HostSurfacePolicy>, admission: Arc<dyn Admission>) -> Self {
        let passthrough = policy.is_passthrough() && admission.is_passthrough();
        Self {
            policy,
            admission,
            passthrough,
        }
    }

    /// 桌面：[`AllLocal`] + [`AlwaysAdmit`]（今天的行为），走快路径。
    pub fn desktop() -> Self {
        Self::new(Arc::new(AllLocal), Arc::new(AlwaysAdmit))
    }

    /// 快路径：调用与请求不经策略、不进门。
    pub fn is_passthrough(&self) -> bool {
        self.passthrough
    }

    pub fn policy(&self) -> &dyn HostSurfacePolicy {
        self.policy.as_ref()
    }

    pub fn admission(&self) -> &dyn Admission {
        self.admission.as_ref()
    }

    /// `call_tool` 的入口：快路径直接放行（本地、不持有凭证），否则 [`tool_preflight`]。
    pub fn tool_preflight(&self, name: &str) -> ToolPreflight {
        if self.passthrough {
            return ToolPreflight::Proceed {
                forward: false,
                guard: AdmissionGuard::unheld(),
            };
        }
        tool_preflight(self.policy(), self.admission(), name)
    }
}

impl std::fmt::Debug for HostSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostSurface")
            .field("passthrough", &self.passthrough)
            .finish_non_exhaustive()
    }
}

/// 豁免进门的非 D 工具：长轮询，否则排空会被它拖满（§8.4.2）。
pub const EXEMPT_TOOLS: &[&str] = &["wait_for_session"];

/// 工具的进门种类：D 集合（在桌面执行）与 [`EXEMPT_TOOLS`] 豁免，其余是 `Write`。
pub fn tool_admission_kind(name: &str) -> AdmissionKind {
    if EXEMPT_TOOLS.contains(&name) || is_desktop_owned(name) {
        AdmissionKind::Exempt
    } else {
        AdmissionKind::Write
    }
}

/// Forwarded tools that may wait long for a reply (`message_contact` with
/// `waitReply`, up to 30 minutes): [`AdmissionKind::ForwardedWait`].
pub const FORWARDED_WAIT_TOOLS: &[&str] = &["message_contact"];

/// The admission kind of a call the policy forwards to the desktop.
pub fn forwarded_admission_kind(name: &str) -> AdmissionKind {
    if FORWARDED_WAIT_TOOLS.contains(&name) {
        AdmissionKind::ForwardedWait
    } else {
        AdmissionKind::Forwarded
    }
}

/// 豁免进门的 REST 路由：健康检查与权限请求的长轮询。
pub const EXEMPT_ROUTES: &[(&str, &str)] = &[
    ("GET", "/api/health"),
    ("POST", worker_permissions::WAIT_PATH),
];

/// REST 路由的进门种类。MCP 挂载点在 HTTP 层豁免：工具调用在 `call_tool` 里进门
/// （streamable-http 的结果从 SSE 流里出来，middleware 的 guard 那时早已释放，§8.4.2）。
pub fn route_admission_kind(method: &Method, path: &str) -> AdmissionKind {
    let exempt_route = EXEMPT_ROUTES
        .iter()
        .any(|(m, p)| *m == method.as_str() && *p == path);
    let mcp_mount = MCP_SURFACE_MOUNTS.iter().any(|(mount, _)| *mount == path)
        || path == cc_panes_core::services::mcp_hub::HUB_PATH;
    if exempt_route || mcp_mount {
        AdmissionKind::Exempt
    } else {
        AdmissionKind::Write
    }
}

/// `call_tool` 进路由之前的两步（§8.4.2 第 2、3 步）：先策略、后进门。
pub enum ToolPreflight {
    /// 进路由（或转发），持有凭证直到调用结束。
    Proceed {
        /// 策略是 [`ToolDisposition::ForwardToDesktop`]：不进路由，直接交给 [`UiToolHost`]。
        forward: bool,
        guard: AdmissionGuard,
    },
    /// 直接回这个结果。
    Reject(rmcp::model::CallToolResult),
}

pub fn tool_preflight(
    policy: &dyn HostSurfacePolicy,
    admission: &dyn Admission,
    name: &str,
) -> ToolPreflight {
    let forward = match policy.for_tool(name) {
        ToolDisposition::Local => false,
        ToolDisposition::ForwardToDesktop => true,
        ToolDisposition::Unavailable(unavailable) => {
            return ToolPreflight::Reject(rmcp::model::CallToolResult::error(vec![
                rmcp::model::Content::text(unavailable.tool_error_text(name)),
            ]));
        }
    };
    let kind = if forward {
        forwarded_admission_kind(name)
    } else {
        tool_admission_kind(name)
    };
    match admission.enter(kind) {
        Some(guard) => ToolPreflight::Proceed { forward, guard },
        None => ToolPreflight::Reject(rmcp::model::CallToolResult::error(vec![
            rmcp::model::Content::text(handover_tool_error_text(name)),
        ])),
    }
}

/// REST 进 handler 之前的两步：先策略、后进门。`Err` 是直接回的 503 正文。
pub fn route_preflight(
    policy: &dyn HostSurfacePolicy,
    admission: &dyn Admission,
    method: &Method,
    path: &str,
) -> std::result::Result<AdmissionGuard, serde_json::Value> {
    if let RouteDisposition::Unavailable(unavailable) = policy.for_route(method, path) {
        return Err(unavailable.route_error_body(path));
    }
    admission
        .enter(route_admission_kind(method, path))
        .ok_or_else(handover_route_error_body)
}

/// REST 的策略与进门 middleware（叠在 `mcp_auth_middleware` 里层）。路由模板取
/// `MatchedPath`（挂载点是挂载前缀），取不到时用请求路径。
///
/// REST handler 各自鉴权（不经 `mcp_auth_middleware`），所以要拒绝时先看凭证：没带有效
/// 令牌（会话令牌或桥令牌，Bearer 或 `?token=`）就回与 handler 相同的 401，保持「鉴权在前」
/// （与 daemon 占位监听一致）。放行时不看凭证，交给 handler 照旧鉴权。
pub async fn host_surface_middleware(
    State(state): State<AppState>,
    request: Request,
    next: middleware::Next,
) -> Response {
    if state.host_surface.is_passthrough() {
        return next.run(request).await;
    }
    let path = request
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map(|matched| mount_or_route(matched.as_str()).to_string())
        .unwrap_or_else(|| request.uri().path().to_string());
    let method = request.method().clone();
    match route_preflight(
        state.host_surface.policy(),
        state.host_surface.admission(),
        &method,
        &path,
    ) {
        Ok(_guard) => next.run(request).await,
        Err(_) if !carries_valid_token(&state, &request) => (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        )
            .into_response(),
        Err(body) => (StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response(),
    }
}

/// 请求带着有效的会话令牌或桥令牌（Bearer 头或 `?token=`）。
fn carries_valid_token(state: &AppState, request: &Request) -> bool {
    let query_token = request.uri().query().and_then(|query| {
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix("token="))
    });
    [&state.token, &state.bridge_token]
        .into_iter()
        .any(|token| {
            verify_token(request.headers(), &token.current())
                || query_token.is_some_and(|value| token.matches(value))
        })
}

/// `nest_service` 的 `MatchedPath` 形如 `/mcp/{*__private__axum_nest_tail_param}`：
/// 只留挂载前缀，策略表按前缀写。
fn mount_or_route(matched: &str) -> &str {
    match matched.find("/{*") {
        Some(at) => &matched[..at],
        None => matched,
    }
}

// ============ UiToolHost（规格名 DesktopToolHost） ============

/// 「桌面执行」工具（§8.4.2 的 D，42 个）：(b) 27 个 + (c1) 12 个。daemon 宿主把它们
/// 经握手转发给桌面；桌面执行转发来的调用时只认这个集合。
pub const DESKTOP_OWNED_TOOLS: [&str; 42] = [
    // (b) 内置浏览器
    "open_browser_tab",
    "browser_navigate",
    "browser_evaluate",
    "browser_screenshot",
    "browser_click",
    "browser_list_tabs",
    "browser_snapshot",
    "browser_click_element",
    "browser_fill",
    "browser_press_key",
    "browser_scroll",
    "browser_close",
    // (b) 编辑器 / 布局
    "open_folder",
    "open_file",
    "close_file",
    "list_open_files",
    "list_panes",
    "close_tab",
    // (b) 工作台画布（状态只在前端）
    "canvas_get",
    "canvas_edit",
    // (b) AI 面板
    "open_ai_panel",
    "update_ai_panel",
    "close_ai_panel",
    "claim_ai_panel",
    "get_ai_panel_events",
    // (b) 原生窗口 / 确认框
    "ccchan_say",
    "gh_pr_merge",
    // (c1) C2 通知
    "trigger_notification",
    // (c1) C3 Bot / Mesh
    "list_contacts",
    "message_contact",
    "create_bot",
    "update_bot",
    "get_bot",
    // (c1) C4 共享 MCP 进程
    "set_cli_launcher_override",
    "clear_cli_launcher_override",
    "import_shared_mcp_from_claude",
    "get_shared_mcp_status",
    "upsert_shared_mcp_server",
    "remove_shared_mcp_server",
    "start_shared_mcp_server",
    "stop_shared_mcp_server",
    "restart_shared_mcp_server",
];

/// `name ∈ D`，编译成 `match`（不线性扫）。守卫测试：与 [`DESKTOP_OWNED_TOOLS`] 在全量目录上逐一一致。
pub fn is_desktop_owned(name: &str) -> bool {
    matches!(
        name,
        "open_browser_tab"
            | "browser_navigate"
            | "browser_evaluate"
            | "browser_screenshot"
            | "browser_click"
            | "browser_list_tabs"
            | "browser_snapshot"
            | "browser_click_element"
            | "browser_fill"
            | "browser_press_key"
            | "browser_scroll"
            | "browser_close"
            | "open_folder"
            | "open_file"
            | "close_file"
            | "list_open_files"
            | "list_panes"
            | "close_tab"
            | "canvas_get"
            | "canvas_edit"
            | "open_ai_panel"
            | "update_ai_panel"
            | "close_ai_panel"
            | "claim_ai_panel"
            | "get_ai_panel_events"
            | "ccchan_say"
            | "gh_pr_merge"
            | "trigger_notification"
            | "list_contacts"
            | "message_contact"
            | "create_bot"
            | "update_bot"
            | "get_bot"
            | "set_cli_launcher_override"
            | "clear_cli_launcher_override"
            | "import_shared_mcp_from_claude"
            | "get_shared_mcp_status"
            | "upsert_shared_mcp_server"
            | "remove_shared_mcp_server"
            | "start_shared_mcp_server"
            | "stop_shared_mcp_server"
            | "restart_shared_mcp_server"
    )
}

/// D 里函数体只在桌面进程有的 17 个（Bot 3、Mesh 2、浏览器 12）：crate 里只有声明，
/// 函数体**总是**经 [`UiToolHost`]（桌面 `LocalDesktopTools`）。其余 25 个的函数体在
/// crate 里，经 `OrchestratorUi` 等端口；daemon 上由策略 [`ToolDisposition::ForwardToDesktop`]
/// 整体转发。
pub const DESKTOP_HOSTED_TOOLS: [&str; 17] = [
    "create_bot",
    "update_bot",
    "get_bot",
    "list_contacts",
    "message_contact",
    "open_browser_tab",
    "browser_navigate",
    "browser_evaluate",
    "browser_screenshot",
    "browser_click",
    "browser_list_tabs",
    "browser_snapshot",
    "browser_click_element",
    "browser_fill",
    "browser_press_key",
    "browser_scroll",
    "browser_close",
];

/// 转发期限（= 现有超时 + 2 s，§8.4.2 的表）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardDeadline {
    Fixed(std::time::Duration),
    /// 期限随参数变：`clamp(args[arg] 或 default, min, max)` 秒 + `slack`。
    /// `unless_false` 指定的布尔参数为 `false` 时（不等回复）只用 `slack`。
    WaitArg {
        arg: &'static str,
        default_secs: u64,
        min_secs: u64,
        max_secs: u64,
        slack: std::time::Duration,
        unless_false: Option<&'static str>,
    },
}

const fn secs(value: u64) -> std::time::Duration {
    std::time::Duration::from_secs(value)
}

/// D 里每个工具的转发期限。守卫测试：键集合与 [`DESKTOP_OWNED_TOOLS`] 逐一相等。
pub const FORWARD_DEADLINES: [(&str, ForwardDeadline); 42] = [
    // 浏览器：CDP 10 s + 前端宽限 1.5 s + 2 s，取整
    ("open_browser_tab", ForwardDeadline::Fixed(secs(14))),
    ("browser_navigate", ForwardDeadline::Fixed(secs(14))),
    ("browser_evaluate", ForwardDeadline::Fixed(secs(14))),
    ("browser_screenshot", ForwardDeadline::Fixed(secs(14))),
    ("browser_click", ForwardDeadline::Fixed(secs(14))),
    ("browser_list_tabs", ForwardDeadline::Fixed(secs(14))),
    ("browser_snapshot", ForwardDeadline::Fixed(secs(14))),
    ("browser_click_element", ForwardDeadline::Fixed(secs(14))),
    ("browser_fill", ForwardDeadline::Fixed(secs(14))),
    ("browser_press_key", ForwardDeadline::Fixed(secs(14))),
    ("browser_scroll", ForwardDeadline::Fixed(secs(14))),
    ("browser_close", ForwardDeadline::Fixed(secs(14))),
    // 编辑器 / 布局：前端查询 5 s + 2 s
    ("open_folder", ForwardDeadline::Fixed(secs(7))),
    ("open_file", ForwardDeadline::Fixed(secs(7))),
    ("close_file", ForwardDeadline::Fixed(secs(7))),
    ("list_open_files", ForwardDeadline::Fixed(secs(7))),
    ("list_panes", ForwardDeadline::Fixed(secs(7))),
    ("close_tab", ForwardDeadline::Fixed(secs(7))),
    // 画布：前端执行 5 s + 2 s
    ("canvas_get", ForwardDeadline::Fixed(secs(7))),
    ("canvas_edit", ForwardDeadline::Fixed(secs(7))),
    // AI 面板：投递 1.5 s + 2 s，取整
    ("open_ai_panel", ForwardDeadline::Fixed(secs(4))),
    ("update_ai_panel", ForwardDeadline::Fixed(secs(4))),
    ("close_ai_panel", ForwardDeadline::Fixed(secs(4))),
    ("claim_ai_panel", ForwardDeadline::Fixed(secs(4))),
    ("get_ai_panel_events", ForwardDeadline::Fixed(secs(4))),
    // 原生窗口 / 确认框：gh 确认框 180 s + 执行余量（实施 S8b-3 时按实测再定）
    ("ccchan_say", ForwardDeadline::Fixed(secs(5))),
    ("gh_pr_merge", ForwardDeadline::Fixed(secs(185))),
    // (c1)
    ("trigger_notification", ForwardDeadline::Fixed(secs(10))),
    ("list_contacts", ForwardDeadline::Fixed(secs(10))),
    (
        "message_contact",
        ForwardDeadline::WaitArg {
            arg: "timeoutSecs",
            default_secs: 300,
            min_secs: 1,
            max_secs: 1800,
            slack: secs(10),
            unless_false: Some("waitReply"),
        },
    ),
    ("create_bot", ForwardDeadline::Fixed(secs(10))),
    ("update_bot", ForwardDeadline::Fixed(secs(10))),
    ("get_bot", ForwardDeadline::Fixed(secs(10))),
    (
        "import_shared_mcp_from_claude",
        ForwardDeadline::Fixed(secs(60)),
    ),
    (
        "set_cli_launcher_override",
        ForwardDeadline::Fixed(secs(10)),
    ),
    (
        "clear_cli_launcher_override",
        ForwardDeadline::Fixed(secs(10)),
    ),
    ("get_shared_mcp_status", ForwardDeadline::Fixed(secs(60))),
    ("upsert_shared_mcp_server", ForwardDeadline::Fixed(secs(60))),
    ("remove_shared_mcp_server", ForwardDeadline::Fixed(secs(60))),
    ("start_shared_mcp_server", ForwardDeadline::Fixed(secs(60))),
    ("stop_shared_mcp_server", ForwardDeadline::Fixed(secs(60))),
    (
        "restart_shared_mcp_server",
        ForwardDeadline::Fixed(secs(60)),
    ),
];

/// 某次转发调用的期限；不在 D 里的工具为 `None`。
pub fn forward_deadline(tool: &str, args: &serde_json::Value) -> Option<std::time::Duration> {
    let (_, deadline) = FORWARD_DEADLINES.iter().find(|(name, _)| *name == tool)?;
    Some(match *deadline {
        ForwardDeadline::Fixed(duration) => duration,
        ForwardDeadline::WaitArg {
            arg,
            default_secs,
            min_secs,
            max_secs,
            slack,
            unless_false,
        } => {
            let waits = unless_false
                .map(|flag| args.get(flag).and_then(serde_json::Value::as_bool) != Some(false))
                .unwrap_or(true);
            if !waits {
                slack
            } else {
                let wait = args
                    .get(arg)
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(default_secs)
                    .clamp(min_secs, max_secs);
                secs(wait) + slack
            }
        }
    })
}

/// 一次「桌面执行」工具调用：可以跨进程转发（只含可序列化的值）。
#[derive(Debug, Clone, PartialEq)]
pub struct UiToolCall {
    pub tool: String,
    pub surface: McpSurface,
    /// 调用方发来的原始参数（rmcp 已按声明的参数类型校验过一遍）。
    pub args: serde_json::Value,
    /// MCP URL 上的 `launchId`（调用方会话身份）。
    pub caller_launch_id: Option<String>,
    /// MCP URL 上的 `acpChatId=bot-<id>`（调用方是 Bot 时）。
    pub caller_bot_id: Option<String>,
}

/// `Ok` = 工具正文；`Err` = `isError` 正文（转发失败等）。
pub type UiToolOutcome = std::result::Result<String, String>;
pub type UiToolFuture<'a> = Pin<Box<dyn Future<Output = UiToolOutcome> + Send + 'a>>;

/// 参数反序列化失败属于 JSON-RPC 层。工具本身的错误文本可以是任意内容，不能靠前缀区分。
#[derive(Debug, PartialEq, Eq)]
pub enum ForwardError {
    InvalidParams(String),
    Tool(String),
}

pub type ForwardFuture<'a> =
    Pin<Box<dyn Future<Output = std::result::Result<String, ForwardError>> + Send + 'a>>;

/// 「桌面执行」工具的函数体端口（规格名 `DesktopToolHost`，§8.4.1）。`state` 由调用方传入，
/// 实现不持有 `AppState`（`AppState` 里挂着这个端口，持有会成 `Arc` 环）。
pub trait UiToolHost: Send + Sync {
    fn call<'a>(&'a self, state: &'a AppState, call: UiToolCall) -> UiToolFuture<'a>;

    /// daemon 直接转发原始参数，反序列化在桌面完成。默认实现沿用本地调用的结果。
    fn forward<'a>(
        &'a self,
        state: &'a AppState,
        call: UiToolCall,
        _cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> ForwardFuture<'a> {
        Box::pin(async move { self.call(state, call).await.map_err(ForwardError::Tool) })
    }
}

/// 没有桌面工具体的宿主（测试桩、尚未接转发的宿主）：一律 `DESKTOP_NOT_RUNNING`，
/// 正文同 S7 `UiError::tool_error_text`。
#[derive(Debug, Default, Clone, Copy)]
pub struct NoUiTools;

impl UiToolHost for NoUiTools {
    fn call<'a>(&'a self, _state: &'a AppState, call: UiToolCall) -> UiToolFuture<'a> {
        Box::pin(async move { Err(desktop_not_running_text(&call.tool)) })
    }
}

/// `DESKTOP_NOT_RUNNING` 的 `isError` 正文（S7 `UiError::tool_error_text` 同形）。
pub fn desktop_not_running_text(tool: &str) -> String {
    serde_json::json!({
        "code": DESKTOP_NOT_RUNNING,
        "retryable": true,
        "mayHaveExecuted": false,
        "tool": tool,
        "message": "no desktop is connected to run this tool",
    })
    .to_string()
}

/// 工具方法的提取器：取工具名、原始参数（**克隆**，不消耗）与调用方身份。必须写在
/// `Parameters<T>` 之前（`Parameters` 会把参数取走）。
pub struct UiToolInvocation {
    pub tool: String,
    pub args: serde_json::Value,
    pub caller_launch_id: Option<String>,
    pub caller_bot_id: Option<String>,
}

impl UiToolInvocation {
    pub fn from_parts(
        tool: &str,
        arguments: Option<&rmcp::model::JsonObject>,
        extensions: &Extensions,
    ) -> Self {
        Self {
            tool: tool.to_string(),
            args: serde_json::Value::Object(arguments.cloned().unwrap_or_default()),
            caller_launch_id: caller_launch_id_from_extensions(extensions),
            caller_bot_id: caller_bot_from_extensions(extensions),
        }
    }

    pub fn into_call(self, surface: McpSurface) -> UiToolCall {
        UiToolCall {
            tool: self.tool,
            surface,
            args: self.args,
            caller_launch_id: self.caller_launch_id,
            caller_bot_id: self.caller_bot_id,
        }
    }
}

impl<S> FromContextPart<ToolCallContext<'_, S>> for UiToolInvocation {
    fn from_context_part(
        context: &mut ToolCallContext<'_, S>,
    ) -> std::result::Result<Self, rmcp::ErrorData> {
        Ok(Self::from_parts(
            &context.name,
            context.arguments.as_ref(),
            &context.request_context.extensions,
        ))
    }
}

impl McpToolHandler {
    /// 「桌面执行」工具的函数体：交给本宿主的 [`UiToolHost`]。
    pub async fn run_ui_tool(&self, invocation: UiToolInvocation) -> UiToolOutcome {
        self.state
            .ui_tools
            .call(&self.state, invocation.into_call(self.surface))
            .await
    }
}

/// 工具方法的提取器：MCP URL 上的 `launchId`（调用方会话身份）。与直接拿 `Extensions`
/// 再 `caller_launch_id_from_extensions` 等价；好处是方法也能不经 rmcp 调用——转发来的调用
/// 没有 `Extensions`，同一个值由 [`UiToolCall::caller_launch_id`] 给出
/// （[`McpToolHandler::run_crate_bodied_desktop_tool`]）。不影响参数 schema。
pub struct CallerLaunchId(pub Option<String>);

impl<S> FromContextPart<ToolCallContext<'_, S>> for CallerLaunchId {
    fn from_context_part(
        context: &mut ToolCallContext<'_, S>,
    ) -> std::result::Result<Self, rmcp::ErrorData> {
        Ok(Self(caller_launch_id_from_extensions(
            &context.request_context.extensions,
        )))
    }
}

// ============ 执行转发来的调用（S8b-3a，桌面侧） ============

/// 桌面执行转发来的调用前的两项检查（§8.4.2「转发的统一规则」）：
/// - `tool ∈ D`：daemon 当宿主时桌面不执行会写编排表的工具；
/// - `tool` 在 `surface` 这个工具面上（core 面只认 `CORE_MCP_TOOLS`）：防止越权扩面。
///
/// `Err` 是拒绝原因（`NOT_FORWARDABLE` / `NOT_ON_SURFACE` 开头），调用方按
/// `UI_TOOL_NOT_FORWARDABLE` 回 daemon。
pub fn check_forwarded_call(tool: &str, surface: McpSurface) -> std::result::Result<(), String> {
    if !is_desktop_owned(tool) {
        return Err(format!(
            "NOT_FORWARDABLE: {tool} is not a desktop-owned tool; the desktop only runs forwarded calls for the {} tools in DESKTOP_OWNED_TOOLS",
            DESKTOP_OWNED_TOOLS.len()
        ));
    }
    if surface == McpSurface::Core && !CORE_MCP_TOOLS.contains(&tool) {
        return Err(format!(
            "NOT_ON_SURFACE: {tool} is not exposed on the core MCP surface"
        ));
    }
    Ok(())
}

/// D 里函数体在本 crate 的 25 个（D 减去 [`DESKTOP_HOSTED_TOOLS`]）。本地调用时它们照旧在
/// 路由里执行；转发来的调用经 [`McpToolHandler::run_crate_bodied_desktop_tool`] 按名执行
/// **同一个方法**。守卫测试：与 `DESKTOP_HOSTED_TOOLS` 不相交、并集恰好是 D。
pub const CRATE_BODIED_DESKTOP_TOOLS: [&str; 25] = [
    "open_folder",
    "open_file",
    "close_file",
    "list_open_files",
    "list_panes",
    "close_tab",
    "canvas_get",
    "canvas_edit",
    "open_ai_panel",
    "update_ai_panel",
    "close_ai_panel",
    "claim_ai_panel",
    "get_ai_panel_events",
    "ccchan_say",
    "gh_pr_merge",
    "trigger_notification",
    "set_cli_launcher_override",
    "clear_cli_launcher_override",
    "import_shared_mcp_from_claude",
    "get_shared_mcp_status",
    "upsert_shared_mcp_server",
    "remove_shared_mcp_server",
    "start_shared_mcp_server",
    "stop_shared_mcp_server",
    "restart_shared_mcp_server",
];

/// rmcp 的 `Parameters` 提取失败时 `invalid_params` 正文的前缀（rmcp 1.3 `handler/server/tool.rs`）。
/// 不经 rmcp 解析参数的地方（[`forwarded_params`]、桌面 `LocalDesktopTools`）用同一个前缀，
/// 执行转发来的调用的一方据此把它认成「参数错」（本地是 JSON-RPC `invalid_params`），
/// 而不是工具的 `isError`。
pub const INVALID_PARAMS_PREFIX: &str = "failed to deserialize parameters: ";

/// 转发来的参数按工具的参数类型解析。错误正文与 rmcp 的 `Parameters` 提取失败时逐字相同
/// （[`INVALID_PARAMS_PREFIX`]）。
pub fn forwarded_params<T: serde::de::DeserializeOwned>(
    args: serde_json::Value,
) -> std::result::Result<rmcp::handler::server::wrapper::Parameters<T>, String> {
    serde_json::from_value(args)
        .map(rmcp::handler::server::wrapper::Parameters)
        .map_err(|error| format!("{INVALID_PARAMS_PREFIX}{error}"))
}

impl McpToolHandler {
    /// 只为按名执行某个工具方法构造的 handler：路由是空的（不为 133 个工具生成 schema），
    /// 方法体只用 `state` 与 `surface`。不要拿它服务 `tools/list`。
    pub fn for_direct_call(state: AppState, surface: McpSurface) -> Self {
        Self {
            state,
            tool_router: ToolRouter::new(),
            surface,
        }
    }

    /// 按名执行 [`CRATE_BODIED_DESKTOP_TOOLS`] 里的一个：调的就是 `#[tool]` 方法本身，
    /// 结果与本地经路由调用逐字相同（这 25 个都回 `String`，即都不是 `isError`）；调用方
    /// 身份取 `call.caller_launch_id`。不是这 25 个时回 `None`。
    pub async fn run_crate_bodied_desktop_tool(&self, call: UiToolCall) -> Option<UiToolOutcome> {
        if !CRATE_BODIED_DESKTOP_TOOLS.contains(&call.tool.as_str()) {
            return None;
        }
        Some(self.run_crate_bodied(call).await)
    }

    async fn run_crate_bodied(&self, call: UiToolCall) -> UiToolOutcome {
        let UiToolCall {
            tool,
            args,
            caller_launch_id,
            caller_bot_id: _,
            surface: _,
        } = call;
        let caller = CallerLaunchId(caller_launch_id);
        Ok(match tool.as_str() {
            // 编辑器 / 布局（5）
            "open_folder" => self.open_folder(forwarded_params(args)?).await,
            "open_file" => self.open_file(forwarded_params(args)?, caller).await,
            "close_file" => self.close_file(forwarded_params(args)?).await,
            "list_open_files" => self.list_open_files().await,
            "list_panes" => self.list_panes().await,
            "close_tab" => self.close_tab(forwarded_params(args)?).await,
            // 工作台画布（2）
            "canvas_get" => self.canvas_get(forwarded_params(args)?).await,
            "canvas_edit" => self.canvas_edit(forwarded_params(args)?).await,
            // AI 面板（5）
            "open_ai_panel" => self.open_ai_panel(forwarded_params(args)?, caller).await,
            "update_ai_panel" => self.update_ai_panel(forwarded_params(args)?, caller).await,
            "close_ai_panel" => self.close_ai_panel(forwarded_params(args)?, caller).await,
            "claim_ai_panel" => self.claim_ai_panel(forwarded_params(args)?, caller).await,
            "get_ai_panel_events" => {
                self.get_ai_panel_events(forwarded_params(args)?, caller)
                    .await
            }
            // 原生窗口 / 确认框（2）
            "ccchan_say" => self.ccchan_say(forwarded_params(args)?).await,
            "gh_pr_merge" => self.gh_pr_merge(forwarded_params(args)?).await,
            // C2 通知（1）
            "trigger_notification" => self.trigger_notification(forwarded_params(args)?).await,
            // 配置写入跟随桌面持有的设置实例，避免旧缓存覆盖同一文件。
            "set_cli_launcher_override" => {
                self.set_cli_launcher_override(forwarded_params(args)?)
                    .await
            }
            "clear_cli_launcher_override" => {
                self.clear_cli_launcher_override(forwarded_params(args)?)
                    .await
            }
            // C4 共享 MCP
            "import_shared_mcp_from_claude" => self.import_shared_mcp_from_claude().await,
            "get_shared_mcp_status" => self.get_shared_mcp_status().await,
            "upsert_shared_mcp_server" => {
                self.upsert_shared_mcp_server(forwarded_params(args)?).await
            }
            "remove_shared_mcp_server" => {
                self.remove_shared_mcp_server(forwarded_params(args)?).await
            }
            "start_shared_mcp_server" => {
                self.start_shared_mcp_server(forwarded_params(args)?).await
            }
            "stop_shared_mcp_server" => self.stop_shared_mcp_server(forwarded_params(args)?).await,
            "restart_shared_mcp_server" => {
                self.restart_shared_mcp_server(forwarded_params(args)?)
                    .await
            }
            other => return Err(format!("{other} has no crate body for forwarded calls")),
        })
    }
}

#[cfg(test)]
#[path = "host_surface_tests.rs"]
mod tests;
