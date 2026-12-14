//! daemon 的编排监听（docs/123 §3.2 第 1 条）：固定端口、编排 token，与 daemon 私有 API
//! 的监听（随机端口、daemon token）**分开**，编排 token 拿不到 daemon API 的任何权限。
//!
//! S8a 只挂：
//! - `GET /api/health`：`service = cc-panes-orchestrator`、daemon pid、本任期 `startedAt`；
//! - 其余一切路径（`/mcp`、`/mcp-full`、`/api/*`、桥子路由）先鉴权，再过在途闸门，然后回
//!   `503 NOT_YET_IN_DAEMON_HOST`：工具面随 S6 第三片进 `cc-panes-orchestrator` 之后由
//!   S8b 接上。闸门关着（交接 / 关停中）时回 `503 ORCHESTRATOR_HANDOVER`（可重试）。

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tracing::{info, warn};

use super::gate::InflightGate;
use super::manifest::{HostIdentity, ORCHESTRATOR_SERVICE};

pub const NOT_YET_IN_DAEMON_HOST: &str = "NOT_YET_IN_DAEMON_HOST";
pub const ORCHESTRATOR_HANDOVER: &str = "ORCHESTRATOR_HANDOVER";

#[derive(Clone)]
struct ListenerState {
    token: Arc<str>,
    identity: HostIdentity,
    gate: Arc<InflightGate>,
}

#[derive(Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

/// 绑定。**不回退 `:0`**：端口来自桌面显式传入的 `--orchestrator-port`（测试除外）。
///
/// 用 std 绑定再交给 tokio：std 在 Windows 上建 socket 时带 `WSA_FLAG_NO_HANDLE_INHERIT`，
/// daemon 拉起的 PTY 子进程不会继承这个监听句柄（桌面 `bind_non_inheritable_listener`
/// 修过的同一类问题）。
pub fn bind(host: &str, port: u16) -> Result<tokio::net::TcpListener, String> {
    let addr: SocketAddr = format!("{host}:{port}")
        .parse()
        .map_err(|error| format!("invalid orchestrator listen address {host}:{port}: {error}"))?;
    let listener = std::net::TcpListener::bind(addr)
        .map_err(|error| format!("cannot bind orchestrator port {host}:{port}: {error}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("cannot make orchestrator listener non-blocking: {error}"))?;
    tokio::net::TcpListener::from_std(listener)
        .map_err(|error| format!("cannot register orchestrator listener: {error}"))
}

pub fn router(token: &str, identity: HostIdentity, gate: Arc<InflightGate>) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .fallback(not_yet_in_daemon_host)
        .with_state(ListenerState {
            token: Arc::from(token),
            identity,
            gate,
        })
}

async fn health(State(state): State<ListenerState>) -> Json<serde_json::Value> {
    Json(json!({
        "status": "ok",
        "service": ORCHESTRATOR_SERVICE,
        "pid": state.identity.pid,
        "startedAt": state.identity.started_at,
    }))
}

fn authorized(state: &ListenerState, headers: &HeaderMap, query: &TokenQuery) -> bool {
    let bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    let candidate = bearer.or(query.token.as_deref());
    candidate.is_some_and(|candidate| {
        cc_panes_core::services::device_token_service::constant_time_eq(
            candidate.as_bytes(),
            state.token.as_bytes(),
        )
    })
}

async fn not_yet_in_daemon_host(
    State(state): State<ListenerState>,
    Query(query): Query<TokenQuery>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if !authorized(&state, &headers, &query) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        )
            .into_response();
    }
    let Some(_inflight) = state.gate.enter() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "code": ORCHESTRATOR_HANDOVER,
                "retryable": true,
                "message": "the orchestration host is handing over; retry shortly",
            })),
        )
            .into_response();
    };
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({
            "code": NOT_YET_IN_DAEMON_HOST,
            "retryable": false,
            "path": uri.path(),
            "message": "the daemon is the orchestration host but this surface has not moved \
                        into it yet (route B S8b); switch orchestrator.host to desktop to use it",
        })),
    )
        .into_response()
}

/// 正在 serve 的编排监听。
pub struct ServeHandle {
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl ServeHandle {
    pub fn spawn(listener: tokio::net::TcpListener, router: Router) -> std::io::Result<Self> {
        let port = listener.local_addr()?.port();
        let (stop, stop_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let result = axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    let _ = stop_rx.await;
                })
                .await;
            if let Err(error) = result {
                warn!(%error, "[orchestrator-host] listener stopped with an error");
            }
        });
        info!(port, "[orchestrator-host] orchestrator listener serving");
        Ok(Self {
            stop: Some(stop),
            task,
        })
    }

    /// 服务器自己停了（出错）。
    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    /// axum graceful 关闭，最多等 `deadline`，超时 abort。返回时监听 socket 一定已关闭
    /// （任务已结束），下一个宿主可以立即绑定同一端口。
    pub async fn stop(mut self, deadline: Duration) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if tokio::time::timeout(deadline, &mut self.task)
            .await
            .is_err()
        {
            warn!("[orchestrator-host] listener did not stop gracefully in time; aborting");
            self.task.abort();
            let _ = (&mut self.task).await;
        }
    }
}
