//! REST 会话 I/O（docs/121 1.10）：会话列表 / 状态、写入 / 提交 / kill、通知、ccchan。
use super::*;

// ---- PTY Control REST 请求 ----

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteToSessionRequest {
    session_id: String,
    text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitToSessionRequest {
    session_id: String,
    text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KillSessionRequest {
    session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerNotificationRequest {
    kind: String,
    title: String,
    body: Option<String>,
    source: Option<String>,
    scope: Option<String>,
    dedupe_key: Option<String>,
    group_key: Option<String>,
    only_when_unfocused: Option<bool>,
    metadata: Option<serde_json::Value>,
    session_id: Option<String>,
    requires_input: Option<bool>,
    input_placeholder: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CcChanSayRequest {
    text: String,
    duration_ms: Option<u64>,
}

/// REST `/api/notifications/trigger`：默认 `source = "api"`，错误串原样返回。
pub fn rest_trigger_notification(
    notifier: &dyn ports::OrchestratorNotifier,
    req: TriggerNotificationRequest,
) -> std::result::Result<crate::notification::NotificationTriggerResult, String> {
    ports::trigger_with_default_source(notifier, req.into(), "api")
}

impl From<TriggerNotificationRequest> for NotificationRequest {
    fn from(value: TriggerNotificationRequest) -> Self {
        Self {
            kind: value.kind,
            title: value.title,
            body: value.body,
            source: value.source,
            scope: value.scope,
            dedupe_key: value.dedupe_key,
            group_key: value.group_key,
            only_when_unfocused: value.only_when_unfocused,
            metadata: value.metadata,
            session_id: value.session_id,
            requires_input: value.requires_input,
            input_placeholder: value.input_placeholder,
        }
    }
}

fn normalize_ccchan_say(
    text: &str,
    duration_ms: Option<u64>,
) -> std::result::Result<(&str, u64), String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("text is required".to_string());
    }
    let duration_ms = duration_ms.unwrap_or(5_400).clamp(1_200, 30_000);
    Ok((text, duration_ms))
}

pub fn emit_ccchan_say(
    ui: &dyn ports::OrchestratorUi,
    text: &str,
    duration_ms: Option<u64>,
) -> std::result::Result<serde_json::Value, String> {
    let (text, duration_ms) = normalize_ccchan_say(text, duration_ms)?;
    // Truncate exactly once, at delivery. Trimming again after truncation would
    // remove whitespace that was inside the original message at character 240.
    let text = text.chars().take(240).collect::<String>();
    ui.ccchan_say(text.clone(), duration_ms)
        .map_err(|error| format!("Failed to deliver ccchan message: {error}"))?;
    Ok(serde_json::json!({
        "success": true,
        "text": text,
        "durationMs": duration_ms,
    }))
}

// ---- PTY Control REST Handlers ----

pub async fn handle_list_sessions(
    headers: HeaderMap,
    State(state): State<AppState>,
) -> impl IntoResponse {
    debug!("REST::list_sessions");
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }

    match query_all_session_statuses(&state).await {
        Ok(statuses) => {
            let ids = statuses.iter().map(|s| s.session_id.clone()).collect();
            let exchanges = session_exchanges(&state, ids, EXCHANGE_LIST_CHARS).await;
            let sessions: Vec<serde_json::Value> = statuses
                .iter()
                .zip(&exchanges)
                .map(|(s, exchange)| {
                    let mut value = serde_json::json!({
                        "sessionId": s.session_id,
                        "status": s.status,
                        "lastOutputAt": s.last_output_at,
                    });
                    exchange.attach(&mut value);
                    value
                })
                .collect();
            (
                StatusCode::OK,
                Json(serde_json::json!({ "sessions": sessions })),
            )
        }
        Err(e) => {
            error!(err = %e, "REST::list_sessions failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!(ApiError {
                    error: format!("Failed to list sessions: {}", e)
                })),
            )
        }
    }
}

pub async fn handle_session_status(
    headers: HeaderMap,
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
) -> impl IntoResponse {
    debug!(session_id = %session_id, "REST::session_status");
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }

    match query_session_status(&state, &session_id).await {
        Ok(Some(status)) => {
            let mut value = serde_json::json!({
                "sessionId": status.session_id,
                "status": status.status,
                "lastOutputAt": status.last_output_at,
            });
            attach_session_exchange(&state, &session_id, &mut value).await;
            (StatusCode::OK, Json(value))
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!(ApiError {
                error: format!("Session '{}' not found", session_id)
            })),
        ),
        Err(e) => {
            error!(session_id = %session_id, err = %e, "REST::session_status failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!(ApiError {
                    error: format!("Failed to get session status: {}", e)
                })),
            )
        }
    }
}

pub async fn handle_write_to_session(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<WriteToSessionRequest>,
) -> impl IntoResponse {
    info!(session_id = %req.session_id, text_len = req.text.len(), "REST::write_to_session");
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }

    if !check_rate_limit(&state.last_request_times, RestEndpoint::WriteToSession) {
        warn!("REST::write_to_session rate limit exceeded");
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!(ApiError {
                error: "Rate limit exceeded".to_string()
            })),
        );
    }

    let sid = req.session_id.clone();
    // 与 MCP write_to_session 共用同一条容错解码，避免两条路径行为分叉。
    let txt = decode_terminal_escapes(&req.text);
    match backend_call(&state, move |backend| backend.write(&sid, &txt)).await {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({ "success": true, "sessionId": req.session_id })),
        ),
        Err(e) => {
            error!(session_id = %req.session_id, err = %e, "REST::write_to_session failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!(ApiError {
                    error: format!("Failed to write to session: {}", e)
                })),
            )
        }
    }
}

pub async fn handle_submit_to_session(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<SubmitToSessionRequest>,
) -> impl IntoResponse {
    info!(session_id = %req.session_id, text_len = req.text.len(), "REST::submit_to_session");
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }

    if !check_rate_limit(&state.last_request_times, RestEndpoint::SubmitToSession) {
        warn!("REST::submit_to_session rate limit exceeded");
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!(ApiError {
                error: "Rate limit exceeded".to_string()
            })),
        );
    }

    // 安全网：长文本外部化为文件，避免 PTY 处理异常
    let fallback_dir = state.app_paths.data_dir().to_string_lossy().to_string();
    let effective_text =
        externalize_long_prompt(&fallback_dir, &uuid::Uuid::new_v4().to_string(), req.text);

    match submit_text_to_session(
        state.terminal_backend.backend(),
        &req.session_id,
        &effective_text,
    )
    .await
    {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({ "success": true, "sessionId": req.session_id })),
        ),
        Err(e) => {
            error!(session_id = %req.session_id, err = %e, "REST::submit_to_session failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!(ApiError {
                    error: format!("Failed to submit to session: {}", e)
                })),
            )
        }
    }
}

pub async fn handle_kill_session(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<KillSessionRequest>,
) -> impl IntoResponse {
    info!(session_id = %req.session_id, "REST::kill_session");
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }

    if !check_rate_limit(&state.last_request_times, RestEndpoint::KillSession) {
        warn!("REST::kill_session rate limit exceeded");
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!(ApiError {
                error: "Rate limit exceeded".to_string()
            })),
        );
    }

    let sid = req.session_id.clone();
    match backend_call(&state, move |backend| {
        backend.kill_with_reason(&sid, KillReason::Mcp)
    })
    .await
    {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({ "success": true, "sessionId": req.session_id })),
        ),
        Err(e) => {
            error!(session_id = %req.session_id, err = %e, "REST::kill_session failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!(ApiError {
                    error: format!("Failed to kill session: {}", e)
                })),
            )
        }
    }
}

pub async fn handle_trigger_notification(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<TriggerNotificationRequest>,
) -> impl IntoResponse {
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }

    if !check_rate_limit(&state.last_request_times, RestEndpoint::TriggerNotification) {
        warn!("REST::trigger_notification rate limit exceeded");
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!(ApiError {
                error: "Rate limit exceeded".to_string()
            })),
        );
    }

    match rest_trigger_notification(state.notifier.as_ref(), req) {
        Ok(result) => (StatusCode::OK, Json(serde_json::json!(result))),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!(ApiError { error })),
        ),
    }
}

pub async fn handle_ccchan_say(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<CcChanSayRequest>,
) -> impl IntoResponse {
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }

    if !check_rate_limit(&state.last_request_times, RestEndpoint::CcchanSay) {
        warn!("REST::ccchan_say rate limit exceeded");
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!(ApiError {
                error: "Rate limit exceeded".to_string()
            })),
        );
    }

    // The REST middleware already admitted this request. Route the UI action over
    // the asynchronous desktop channel without blocking a term worker.
    if !state.host_surface.is_passthrough()
        && state.host_surface.policy().for_tool("ccchan_say")
            == host_surface::ToolDisposition::ForwardToDesktop
    {
        return forward_ccchan_say(&state, req).await;
    }

    match emit_ccchan_say(state.ui.as_ref(), &req.text, req.duration_ms) {
        Ok(result) => (StatusCode::OK, Json(result)),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!(ApiError { error })),
        ),
    }
}

async fn forward_ccchan_say(
    state: &AppState,
    req: CcChanSayRequest,
) -> (StatusCode, Json<serde_json::Value>) {
    let (text, duration_ms) = match normalize_ccchan_say(&req.text, req.duration_ms) {
        Ok(args) => args,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!(ApiError { error })),
            )
        }
    };
    let call = host_surface::UiToolCall {
        tool: "ccchan_say".into(),
        surface: McpSurface::Full,
        args: serde_json::json!({"text": text, "durationMs": duration_ms}),
        caller_launch_id: None,
        caller_bot_id: None,
    };
    match state.ui_tools.forward(state, call, None).await {
        Ok(body) => match serde_json::from_str::<serde_json::Value>(&body) {
            Ok(value) if value["success"] == true => (StatusCode::OK, Json(value)),
            _ => {
                // The local ccchan_say tool returns delivery failures as plain text.
                let error = body.strip_prefix("错误: ").unwrap_or(&body).to_owned();
                (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!(ApiError { error })),
                )
            }
        },
        Err(host_surface::ForwardError::InvalidParams(error)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!(ApiError { error })),
        ),
        Err(host_surface::ForwardError::Tool(error)) => {
            let body = serde_json::from_str(&error)
                .unwrap_or_else(|_| serde_json::json!(ApiError { error }));
            (StatusCode::SERVICE_UNAVAILABLE, Json(body))
        }
    }
}
