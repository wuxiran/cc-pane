//! 编排端口的 axum 路由（docs/121 1.10）：REST / MCP / 桥子路由的挂载表与 middleware 栈，
//! 以及 REST 统一错误体 `ApiError`。
use super::*;

/// API 错误响应
#[derive(Debug, Serialize)]
pub struct ApiError {
    pub error: String,
}

// ============ 路由构建 ============

const TASK_QUEUE_PERMISSION_REQUEST_PATH: &str = "/api/task-queue/permission-request";

/// 挂在编排端口上的四个桥子路由（`/acp`、`/mesh`、`/automations`、`/provider-export`）。
/// 它们的 State 直接持有 `AppHandle`，由组合根 `start()` 构造好交给 [`build_router`]（阶段 2.6）；
/// 挂载路径仍在 `build_router` 里。
pub(super) struct BridgeSubRouters {
    pub(super) acp: Router,
    pub(super) mesh: Router,
    pub(super) automations: Router,
    pub(super) provider_export: Router,
}

/// 桥子路由的凭证：取自 AppState 的两枚令牌（同一份句柄，轮换可见）。
pub(super) fn bridge_credentials(
    state: &AppState,
) -> crate::services::bridge_auth::BridgeCredentials {
    crate::services::bridge_auth::BridgeCredentials::new(
        state.token.clone(),
        state.bridge_token.clone(),
    )
}

pub(super) fn build_router(
    state: AppState,
    heavy_jobs: Arc<crate::services::HeavyJobGateState>,
    bridge: BridgeSubRouters,
) -> Router {
    use rmcp::transport::streamable_http_server::{
        session::local::LocalSessionManager, StreamableHttpService,
    };

    // M1: 收紧 CORS — 仅允许本地 Origin
    let cors = tower_http::cors::CorsLayer::new()
        .allow_origin(tower_http::cors::AllowOrigin::predicate(|origin, _| {
            crate::services::local_origin::is_allowed_local_origin(origin.as_bytes())
        }))
        .allow_methods(tower_http::cors::Any)
        .allow_headers(tower_http::cors::Any);

    // MCP Server 层：挂载点与工具面的对应关系见 [`MCP_SURFACE_MOUNTS`]。
    let mcp_surface_services = MCP_SURFACE_MOUNTS.map(|(path, surface)| {
        let surface_state = state.clone();
        let service = StreamableHttpService::new(
            move || Ok(McpToolHandler::for_surface(surface_state.clone(), surface)),
            Arc::new(LocalSessionManager::default()),
            Default::default(),
        );
        (path, service)
    });

    // docs/113：共享 MCP 聚合入口。与资源库 Hub 卡片共用 app 管理的那一份（缓存一致）。
    let hub = state.late_services.mcp_hub.get().unwrap_or_else(|| {
        Arc::new(cc_panes_core::services::McpHubService::new(
            state.shared_mcp_service.clone(),
        ))
    });
    let mcp_hub_service = StreamableHttpService::new(
        move || {
            Ok(super::super::mcp_hub_handler::McpHubHandler::new(
                hub.clone(),
            ))
        },
        Arc::new(LocalSessionManager::default()),
        Default::default(),
    );

    // M2: MCP 路由通过 auth middleware 校验 Bearer token
    let mut router = Router::new()
        .route("/api/launch-task", post(handle_launch_task))
        .route(
            super::dispatch_retry::RETRY_PATH,
            post(dispatch_retry::handle_retry),
        )
        .route("/api/projects", get(handle_list_projects))
        .route("/api/task-status/{task_id}", get(handle_task_status))
        .route("/api/sessions", get(handle_list_sessions))
        .route(
            "/api/session-status/{session_id}",
            get(handle_session_status),
        )
        .route("/api/write-to-session", post(handle_write_to_session))
        .route("/api/submit-to-session", post(handle_submit_to_session))
        .route("/api/kill-session", post(handle_kill_session))
        .route(
            "/api/terminal/session-started",
            post(handle_session_started),
        )
        .route(
            "/api/terminal/session-identity-cleared",
            post(handle_session_identity_cleared),
        )
        .route(
            "/api/notifications/trigger",
            post(handle_trigger_notification),
        )
        .route("/api/ccchan/say", post(handle_ccchan_say))
        .route("/api/hook-event", post(handle_hook_event))
        .route(
            TASK_QUEUE_PERMISSION_REQUEST_PATH,
            post(handle_task_queue_permission_request),
        )
        .route(
            super::worker_permissions::WAIT_PATH,
            post(worker_permissions::handle_wait),
        )
        .route("/api/memory/recall", post(handle_memory_recall))
        .route("/api/plan/tag", post(handle_plan_tag))
        .route("/api/plan/recent", get(handle_plan_recent))
        .route("/api/plan/search", post(handle_plan_search))
        .route("/api/plan/archive", post(handle_plan_set_archived))
        .route("/api/health", get(handle_health))
        // W8 重负载门禁：独立小路由，自带 Bearer 校验；WSL 会话也只能到这里（到不了 daemon）
        .nest_service(
            "/api/heavy-jobs",
            crate::services::heavy_job_routes::router(heavy_jobs),
        )
        // ACP 移动桥（docs/112 §3）：独立小路由，自带 Bearer 校验；cc-panes-web 反向代理到这里
        .nest_service("/acp", bridge.acp)
        // Bot 组网（docs/112 §5）：同上，独立小路由 + Bearer；web 的 /api/bots*、/api/contacts* 代理到这里
        .nest_service("/mesh", bridge.mesh)
        // 定时任务（docs/95）：同上，独立小路由 + Bearer；web 的 /api/automations* 代理到这里
        .nest_service("/automations", bridge.automations)
        // 「导出到手机」（docs/112 §6）：web 的 POST /api/providers/export 核实设备令牌后转发到这里
        .nest_service("/provider-export", bridge.provider_export)
        .nest_service(cc_panes_core::services::mcp_hub::HUB_PATH, mcp_hub_service);
    for (path, service) in mcp_surface_services {
        router = router.nest_service(path, service);
    }
    router
        .layer(middleware::from_fn(inject_mcp_accept_headers))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            mcp_auth_middleware,
        ))
        .layer(cors)
        .layer(DefaultBodyLimit::max(10 * 1024 * 1024)) // 10MB — 最后加 = 最外层最先执行
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_queue_permission_request_route_path_is_stable() {
        assert_eq!(
            TASK_QUEUE_PERMISSION_REQUEST_PATH,
            "/api/task-queue/permission-request"
        );
    }
}
