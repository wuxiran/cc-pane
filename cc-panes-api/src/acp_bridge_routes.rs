//! Shared ACP HTTP and WebSocket transport. The hosting runtime owns child
//! processes. Session and bridge authorization remain host responsibilities.
use std::sync::Arc;

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path as UrlPath, Query, Request, State,
    },
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use cc_panes_core::services::{acp_engine::AcpEngineInfo, AcpChatSnapshot};
use futures_util::future::BoxFuture;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::acp_bridge_ws::{pump, AcpEventSource, FrameSink};
use cc_panes_core::services::acp_chat_service::bridge::MOBILE_CHAT_PREFIX;

use cc_panes_core::services::{AcpChatService, UserPrompt};
use cc_panes_core::utils::{AppError, AppResult};

/// web 代理告知请求来源的头。缺失 / 不合法时按 `mobile`。
pub const ORIGIN_HEADER: &str = "x-ccpanes-origin";
const DEFAULT_ORIGIN: &str = "mobile";

pub trait AcpBridgeHost: Send + Sync {
    fn authorize(&self, request: &mut Request) -> bool;
    fn runtime(&self) -> tokio::runtime::Handle;
    fn service(&self) -> Option<Arc<AcpChatService>>;
    fn engines(&self) -> BoxFuture<'static, AppResult<Vec<AcpEngineInfo>>>;
    fn start(
        &self,
        chat_id: String,
        request: CreateChatBody,
    ) -> BoxFuture<'static, AppResult<AcpChatSnapshot>>;
}

pub type AcpBridgeState = Arc<dyn AcpBridgeHost>;

fn service_unavailable() -> Response {
    error_response(
        StatusCode::SERVICE_UNAVAILABLE,
        "ACP_HOST_UNAVAILABLE",
        "ACP chat service is not ready",
    )
}

pub fn router(state: AcpBridgeState) -> Router {
    Router::new()
        .route("/engines", get(list_engines))
        .route("/history", get(list_history))
        .route("/chats", get(list_chats).post(create_chat))
        .route("/chats/{chat_id}", get(get_chat).delete(stop_chat))
        .route("/chats/{chat_id}/prompt", post(prompt))
        .route("/chats/{chat_id}/cancel", post(cancel))
        .route("/chats/{chat_id}/mode", post(set_mode))
        .route("/chats/{chat_id}/model", post(set_model))
        .route("/chats/{chat_id}/config", post(set_config))
        .route("/chats/{chat_id}/permission", post(respond_permission))
        .route("/chats/{chat_id}/elicitation", post(respond_elicitation))
        .route("/ws/{chat_id}", get(ws_upgrade))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_bearer,
        ))
        .with_state(state)
}

async fn require_bearer(
    State(state): State<AcpBridgeState>,
    mut request: Request,
    next: Next,
) -> Response {
    // 会话令牌也放行，但剥掉来源头（见 bridge_auth）。
    if !state.authorize(&mut request) {
        return error_response(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Invalid or missing Bearer token",
        );
    }
    next.run(request).await
}

fn error_response(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({"code": code, "message": message}))).into_response()
}

pub fn status_for_code(code: &str) -> StatusCode {
    match code {
        "ACP_SESSION_NOT_FOUND" => StatusCode::NOT_FOUND,
        "ACP_CWD_INVALID"
        | "ACP_ENGINE_UNKNOWN"
        | "ACP_CHAT_ID_REQUIRED"
        | "ACP_BAD_REQUEST"
        | "ACP_BAD_SESSION_ID"
        | "ACP_PROMPT_REQUIRED"
        | "ACP_INVALID_ANSWER" => StatusCode::BAD_REQUEST,
        // Retryable: the daemon is shutting down and admits no new work.
        "ACP_DESKTOP_REQUIRED" | "HOST_STOPPING" => StatusCode::SERVICE_UNAVAILABLE,
        "ACP_CHAT_OWNED"
        | "ACP_ENGINE_UNAVAILABLE"
        | "ACP_TURN_IN_PROGRESS"
        | "ACP_SESSION_NOT_READY"
        | "ACP_PERMISSION_NOT_PENDING" => StatusCode::CONFLICT,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

pub fn app_error_response(error: AppError) -> Response {
    let code = error.code().unwrap_or("ACP_ERROR").to_string();
    error_response(status_for_code(&code), &code, error.message())
}

/// The HTTP listener may end before the chat. Run on the owning runtime.
async fn run_on_app<T, Fut>(state: &AcpBridgeState, fut: Fut) -> Response
where
    T: serde::Serialize + Send + 'static,
    Fut: std::future::Future<Output = AppResult<T>> + Send + 'static,
{
    match state.runtime().spawn(fut).await {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(error)) => app_error_response(error),
        Err(error) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "ACP_ERROR",
            &error.to_string(),
        ),
    }
}

macro_rules! service_or_return {
    ($state:expr) => {
        match $state.service() {
            Some(service) => service,
            None => return service_unavailable(),
        }
    };
}

/// `x-ccpanes-origin`（URL 编码）：只接受 `mobile` 或 `device:<可打印短名>`。
pub fn request_origin(headers: &HeaderMap) -> String {
    let Some(raw) = headers.get(ORIGIN_HEADER).and_then(|v| v.to_str().ok()) else {
        return DEFAULT_ORIGIN.to_string();
    };
    let Ok(decoded) = urlencoding::decode(raw.trim()) else {
        return DEFAULT_ORIGIN.to_string();
    };
    let value = decoded.trim();
    let valid = value == "mobile"
        || value.strip_prefix("device:").is_some_and(|name| {
            !name.is_empty() && name.len() <= 64 && name.chars().all(|c| !c.is_control())
        });
    if valid {
        value.to_string()
    } else {
        DEFAULT_ORIGIN.to_string()
    }
}

async fn list_engines(State(state): State<AcpBridgeState>) -> Response {
    run_on_app(&state, state.engines()).await
}

async fn list_history(State(state): State<AcpBridgeState>) -> Response {
    let service = service_or_return!(state);
    Json(service.list_chat_history()).into_response()
}

async fn list_chats(State(state): State<AcpBridgeState>) -> Response {
    let service = service_or_return!(state);
    Json(service.list_live_chats().await).into_response()
}

#[derive(Debug, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateChatBody {
    pub engine_id: String,
    pub cwd: String,
    #[serde(default)]
    pub resume_acp_session_id: Option<String>,
    #[serde(default)]
    pub auto_approve_kinds: Option<Vec<String>>,
}

/// cwd 必须是已存在的绝对目录（portable-pty 静默回退 HOME 那一类坑：宁可拒绝，
/// 也不让 agent 在错误目录里干活）。
pub fn validate_cwd(cwd: &str) -> AppResult<String> {
    let trimmed = cwd.trim();
    let path = std::path::Path::new(trimmed);
    if trimmed.is_empty() || !path.is_absolute() || !path.is_dir() {
        return Err(AppError::coded(
            "ACP_CWD_INVALID",
            format!("cwd must be an existing absolute directory: {trimmed}"),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn chat_envelope(
    service: &AcpChatService,
    snapshot: cc_panes_core::services::AcpChatSnapshot,
) -> Value {
    let last_seq = service.last_event_seq(&snapshot.chat_id);
    json!({"snapshot": snapshot, "lastSeq": last_seq})
}

async fn create_chat(
    State(state): State<AcpBridgeState>,
    Json(mut body): Json<CreateChatBody>,
) -> Response {
    let service = service_or_return!(state);
    let cwd = match validate_cwd(&body.cwd) {
        Ok(cwd) => cwd,
        Err(error) => return app_error_response(error),
    };
    let engine_id = body.engine_id.trim().to_string();
    if engine_id.is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "ACP_ENGINE_UNKNOWN",
            "engineId is required",
        );
    }
    body.cwd = cwd;
    body.engine_id = engine_id;
    let chat_id = format!("{MOBILE_CHAT_PREFIX}{}", uuid::Uuid::new_v4());
    let start = state.start(chat_id, body);
    let runtime = state.runtime();
    run_on_app(&state, async move {
        let snapshot = start.await?;
        ensure_mobile_reaper(service.clone(), runtime);
        Ok(chat_envelope(&service, snapshot))
    })
    .await
}

/// 手机建的 chat 的空闲回收：有手机 chat 时才跑（每 5 分钟一轮），全部回收完就退出，
/// 下次新建再起。不按 chat 起常驻任务。
fn ensure_mobile_reaper(service: Arc<AcpChatService>, runtime: tokio::runtime::Handle) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNNING: AtomicBool = AtomicBool::new(false);
    const SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(5 * 60);
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    runtime.spawn(async move {
        loop {
            tokio::time::sleep(SWEEP_EVERY).await;
            let reclaimed = service
                .reclaim_idle_mobile_chats(
                    cc_panes_core::services::acp_chat_service::bridge::MOBILE_CHAT_IDLE,
                )
                .await;
            if !reclaimed.is_empty() {
                tracing::info!(count = reclaimed.len(), "reclaimed idle mobile ACP chats");
            }
            if !service.has_mobile_chats().await {
                RUNNING.store(false, Ordering::Release);
                // 退出窗口里又建了新 chat（其 ensure 看到的还是 running）：接着跑。
                if service.has_mobile_chats().await && !RUNNING.swap(true, Ordering::AcqRel) {
                    continue;
                }
                return;
            }
        }
    });
}

async fn get_chat(
    State(state): State<AcpBridgeState>,
    UrlPath(chat_id): UrlPath<String>,
) -> Response {
    let service = service_or_return!(state);
    match service.snapshot(&chat_id).await {
        Some(snapshot) => Json(chat_envelope(&service, snapshot)).into_response(),
        None => error_response(
            StatusCode::NOT_FOUND,
            "ACP_SESSION_NOT_FOUND",
            "ACP chat session was not found",
        ),
    }
}

async fn stop_chat(
    State(state): State<AcpBridgeState>,
    UrlPath(chat_id): UrlPath<String>,
) -> Response {
    let service = service_or_return!(state);
    run_on_app(&state, async move {
        service.stop(&chat_id).await.map(|()| json!({"ok": true}))
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromptBody {
    blocks: Vec<Value>,
    #[serde(default)]
    prompt_id: Option<String>,
}

async fn prompt(
    State(state): State<AcpBridgeState>,
    UrlPath(chat_id): UrlPath<String>,
    headers: HeaderMap,
    Json(body): Json<PromptBody>,
) -> Response {
    let service = service_or_return!(state);
    if body.blocks.is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "ACP_PROMPT_REQUIRED",
            "blocks cannot be empty",
        );
    }
    let user = UserPrompt::new(body.prompt_id, request_origin(&headers));
    let prompt_id = user.prompt_id.clone();
    // 手机网络重试：同一 promptId 已被接纳过就不再发第二轮。
    if service.has_prompt(&chat_id, &prompt_id) {
        return Json(json!({"promptId": prompt_id, "duplicate": true})).into_response();
    }
    run_on_app(&state, async move {
        service
            .prompt_from(&chat_id, body.blocks, user)
            .await
            .map(|()| json!({"promptId": prompt_id}))
    })
    .await
}

async fn cancel(
    State(state): State<AcpBridgeState>,
    UrlPath(chat_id): UrlPath<String>,
) -> Response {
    let service = service_or_return!(state);
    run_on_app(&state, async move {
        service.cancel(&chat_id).await.map(|()| json!({"ok": true}))
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModeBody {
    mode_id: String,
}

async fn set_mode(
    State(state): State<AcpBridgeState>,
    UrlPath(chat_id): UrlPath<String>,
    Json(body): Json<ModeBody>,
) -> Response {
    let service = service_or_return!(state);
    run_on_app(&state, async move {
        service
            .set_mode(&chat_id, body.mode_id)
            .await
            .map(|()| json!({"ok": true}))
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelBody {
    model_id: String,
}

async fn set_model(
    State(state): State<AcpBridgeState>,
    UrlPath(chat_id): UrlPath<String>,
    Json(body): Json<ModelBody>,
) -> Response {
    let service = service_or_return!(state);
    run_on_app(&state, async move {
        service
            .set_model(&chat_id, body.model_id)
            .await
            .map(|()| json!({"ok": true}))
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigBody {
    config_id: String,
    value: Value,
}

async fn set_config(
    State(state): State<AcpBridgeState>,
    UrlPath(chat_id): UrlPath<String>,
    Json(body): Json<ConfigBody>,
) -> Response {
    let service = service_or_return!(state);
    run_on_app(&state, async move {
        service
            .set_config_option(&chat_id, body.config_id, body.value)
            .await
            .map(|()| json!({"ok": true}))
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionBody {
    request_key: String,
    /// `null` = 取消。
    #[serde(default)]
    option_id: Option<String>,
}

async fn respond_permission(
    State(state): State<AcpBridgeState>,
    UrlPath(chat_id): UrlPath<String>,
    headers: HeaderMap,
    Json(body): Json<PermissionBody>,
) -> Response {
    let service = service_or_return!(state);
    let by = request_origin(&headers);
    run_on_app(&state, async move {
        service
            .respond_permission_by(&chat_id, body.request_key, body.option_id, &by)
            .await
            .map(|()| json!({"ok": true}))
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ElicitationBody {
    request_key: String,
    response: Value,
}

async fn respond_elicitation(
    State(state): State<AcpBridgeState>,
    UrlPath(chat_id): UrlPath<String>,
    headers: HeaderMap,
    Json(body): Json<ElicitationBody>,
) -> Response {
    let service = service_or_return!(state);
    let action = body.response.get("action").and_then(Value::as_str);
    if !matches!(action, Some("accept" | "decline" | "cancel")) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "ACP_BAD_REQUEST",
            "response.action must be accept, decline or cancel",
        );
    }
    let by = request_origin(&headers);
    run_on_app(&state, async move {
        service
            .respond_elicitation_by(&chat_id, body.request_key, body.response, &by)
            .await
            .map(|()| json!({"ok": true}))
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WsQuery {
    #[serde(default)]
    after_seq: Option<u64>,
}

async fn ws_upgrade(
    State(state): State<AcpBridgeState>,
    UrlPath(chat_id): UrlPath<String>,
    Query(query): Query<WsQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    let service = service_or_return!(state);
    // 升级前确认 chat 有事件日志：握手阶段以 HTTP 404 回，代理侧原样转给客户端。
    if service.subscribe_events(&chat_id, 0).is_none() {
        return error_response(
            StatusCode::NOT_FOUND,
            "ACP_SESSION_NOT_FOUND",
            "ACP chat has no event log",
        );
    }
    let after_seq = query.after_seq.unwrap_or(0);
    ws.on_upgrade(move |socket| serve_socket(socket, service, chat_id, after_seq))
}

struct SocketSink(futures_util::stream::SplitSink<WebSocket, Message>);

impl FrameSink for SocketSink {
    async fn send_frame(&mut self, frame: Value) -> bool {
        self.0
            .send(Message::Text(frame.to_string().into()))
            .await
            .is_ok()
    }
}

async fn serve_socket(
    socket: WebSocket,
    service: Arc<AcpChatService>,
    chat_id: String,
    after_seq: u64,
) {
    let (tx, mut rx) = socket.split();
    let mut sink = SocketSink(tx);
    // 下行为主；上行只用来感知断开（客户端发来的文本忽略）。
    let closed = async move {
        while let Some(Ok(message)) = rx.next().await {
            if matches!(message, Message::Close(_)) {
                break;
            }
        }
    };
    let source: Arc<dyn AcpEventSource> = service;
    pump(source, &chat_id, after_seq, &mut sink, closed).await;
    let _ = sink.0.close().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_header_is_validated() {
        let mut headers = HeaderMap::new();
        assert_eq!(request_origin(&headers), "mobile");
        headers.insert(ORIGIN_HEADER, "device:Wu's iPhone".parse().unwrap());
        assert_eq!(request_origin(&headers), "device:Wu's iPhone");
        let encoded = urlencoding::encode("device:吴的 iPhone").into_owned();
        headers.insert(ORIGIN_HEADER, encoded.parse().unwrap());
        assert_eq!(request_origin(&headers), "device:吴的 iPhone");
        headers.insert(ORIGIN_HEADER, "desktop".parse().unwrap());
        assert_eq!(
            request_origin(&headers),
            "mobile",
            "cannot impersonate desktop"
        );
        headers.insert(ORIGIN_HEADER, "device:".parse().unwrap());
        assert_eq!(request_origin(&headers), "mobile");
    }

    #[test]
    fn cwd_must_be_an_existing_absolute_directory() {
        let dir = std::env::temp_dir();
        assert!(validate_cwd(&dir.to_string_lossy()).is_ok());
        assert_eq!(
            validate_cwd("relative/dir").unwrap_err().code(),
            Some("ACP_CWD_INVALID")
        );
        let missing = dir.join(format!("missing-{}", uuid::Uuid::new_v4()));
        assert!(validate_cwd(&missing.to_string_lossy()).is_err());
    }

    #[test]
    fn error_codes_map_to_http_status() {
        assert_eq!(
            status_for_code("ACP_SESSION_NOT_FOUND"),
            StatusCode::NOT_FOUND
        );
        assert_eq!(status_for_code("ACP_CWD_INVALID"), StatusCode::BAD_REQUEST);
        assert_eq!(
            status_for_code("HOST_STOPPING"),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            status_for_code("ACP_TURN_IN_PROGRESS"),
            StatusCode::CONFLICT
        );
        assert_eq!(
            status_for_code("ACP_ERROR"),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }
}

/// The desktop selects a registered engine, never an executable or arbitrary environment.
#[derive(serde::Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DesktopAction {
    Start {
        launch: CreateChatBody,
    },
    Get,
    Undo {
        edit: cc_panes_core::services::UndoAcpFileEdit,
    },
    ActiveIn {
        cwd: String,
    },
    Prompt {
        blocks: Vec<Value>,
        prompt_id: Option<String>,
    },
    Cancel,
    Stop,
    Mode {
        mode_id: String,
    },
    Model {
        model_id: String,
    },
    Config {
        config_id: String,
        value: Value,
    },
    Approvals {
        kinds: Vec<String>,
    },
    Permission {
        request_key: String,
        option_id: Option<String>,
    },
    Elicitation {
        request_key: String,
        response: Value,
    },
}
