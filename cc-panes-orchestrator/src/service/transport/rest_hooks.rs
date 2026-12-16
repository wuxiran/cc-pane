//! REST hook 事件总线（docs/121 1.10）：`/api/hook-event`、task-queue 权限请求、
//! `/api/terminal/session-started`、`/api/terminal/session-identity-cleared`。
use super::*;
use cc_cli_adapters::HookTurnInfo;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStartedRequest {
    launch_id: String,
    pty_session_id: String,
    resume_session_id: String,
    cli_tool: String,
    runtime_kind: String,
    wsl_distro: Option<String>,
    cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionIdentityClearedRequest {
    launch_id: String,
    pty_session_id: String,
    old_resume_session_id: String,
}

/// `history-updated`（session-started）payload，前端契约。
/// 广播的是落库后的身份（来源优先级可能保留了更高优先级的旧值），不是请求里的值。
pub fn session_started_history_payload(
    record_id: impl Serialize,
    req: &SessionStartedRequest,
    stored_resume_session_id: &str,
    stored_resume_source: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "source": "session-started",
        "recordId": record_id,
        "launchId": req.launch_id,
        "ptySessionId": req.pty_session_id,
        "resumeSessionId": stored_resume_session_id,
        "resumeSource": stored_resume_source,
    })
}

/// `history-updated`（session-clear）payload，前端契约。
pub fn session_identity_cleared_history_payload(
    record_id: impl Serialize,
    req: &SessionIdentityClearedRequest,
) -> serde_json::Value {
    serde_json::json!({
        "source": "session-clear",
        "recordId": record_id,
        "launchId": req.launch_id,
        "ptySessionId": req.pty_session_id,
        "oldResumeSessionId": req.old_resume_session_id,
        "resumeSessionId": serde_json::Value::Null,
    })
}

// ============ Hook 事件总线（阶段 2.3） ============
//
// 所有 cc-panes-cli-hook 子命令通过此端点上报 cc-pane 抽象事件。
// 主进程的 SessionStateMachine 消费事件 → 更新状态点 → 触发通知。
//
// 鉴权：Bearer token（与其他 /api/* 一致）。
// 频率限制：**不走** check_rate_limit。原因：hook 是可信高频调用方
// （每个工具调用都会触发 ToolBefore/ToolAfter），rate_limit 会误伤。

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookEventRequest {
    /// cc-pane 事件名（与 cc-panes-cli-hook 子命令名一致）：
    /// session-init / session-resume / session-end / prompt-before /
    /// tool-before / tool-after / turn-end / before-compact /
    /// waiting-input / error
    cc_pane_event: String,
    /// PTY 会话 ID（由 hook 进程的 CC_PANES_PTY_SESSION_ID env 注入）
    pty_session_id: String,
    /// 可选：TaskBinding ID（hook 上报 TurnEnd/SessionEnd 时用于回写 completionSummary）
    #[serde(default)]
    task_binding_id: Option<String>,
    /// hook stdin 原文（不同事件字段不同，state machine 内部按需取）
    #[serde(default)]
    payload: serde_json::Value,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskQueuePermissionRequest {
    pty_session_id: String,
    payload: serde_json::Value,
}

fn task_queue_permission_http_response<F>(
    headers: &HeaderMap,
    expected_token: &str,
    responder: F,
) -> Response
where
    F: FnOnce()
        -> std::result::Result<cc_panes_core::services::UnattendedPermissionDecision, String>,
{
    use cc_panes_core::services::UnattendedPermissionDecision;

    if !verify_token(headers, expected_token) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        )
            .into_response();
    }
    match responder() {
        Ok(UnattendedPermissionDecision::AllowNew)
        | Ok(UnattendedPermissionDecision::AllowExisting) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "hookSpecificOutput": {
                    "decision": { "behavior": "allow" }
                }
            })),
        )
            .into_response(),
        Ok(UnattendedPermissionDecision::NoDecision) | Err(_) => {
            StatusCode::NO_CONTENT.into_response()
        }
    }
}

/// A stale automatic grant degrades to the existing manual review path.
/// Recheck even when a previous decision was found in the deduplication table.
fn unattended_while_owned(
    permitted: impl Fn() -> bool,
    decide: impl FnOnce() -> std::result::Result<
        cc_panes_core::services::UnattendedPermissionDecision,
        String,
    >,
) -> std::result::Result<cc_panes_core::services::UnattendedPermissionDecision, String> {
    use cc_panes_core::services::UnattendedPermissionDecision::NoDecision;
    if !permitted() {
        return Ok(NoDecision);
    }
    let decision = decide()?;
    Ok(if decision == NoDecision || permitted() {
        decision
    } else {
        NoDecision
    })
}

pub async fn handle_task_queue_permission_request(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<TaskQueuePermissionRequest>,
) -> Response {
    if !verify_token(&headers, &state.token.current()) {
        return task_queue_permission_http_response(&headers, &state.token.current(), || {
            Ok(cc_panes_core::services::UnattendedPermissionDecision::NoDecision)
        });
    }

    let cli_tool = match state
        .launch_history_service
        .find_by_pty_session_id(&req.pty_session_id)
    {
        Ok(Some(record)) => record.cli_tool,
        Ok(None) => return StatusCode::NO_CONTENT.into_response(),
        Err(error) => {
            warn!(
                session_id = %req.pty_session_id,
                error = %error,
                "permission request session lookup failed"
            );
            return StatusCode::NO_CONTENT.into_response();
        }
    };

    let service = state.task_queue_service.clone();
    let owner = state.terminal_backend.clone();
    let lease = state.late_services.orchestration_lease.get();
    let backend = owner.backend();
    let session_id = req.pty_session_id;
    let payload = req.payload;
    let route_payload = payload.clone();
    let route_cli_tool = cli_tool.clone();
    let responder_session_id = session_id.clone();
    let decision = tokio::task::spawn_blocking(move || {
        unattended_while_owned(
            || owner.may_authorize_unattended(&responder_session_id, lease.as_deref()),
            || {
                service
                    .authorize_unattended_permission_request(
                        &responder_session_id,
                        &cli_tool,
                        &payload,
                        backend.as_ref(),
                        unix_time_millis() as i64,
                    )
                    .map_err(|error| error.to_string())
            },
        )
    })
    .await
    .map_err(|error| error.to_string())
    .and_then(|result| result);

    // 队列无人值守没放行时，看要不要先交给 leader 审（docs/120 Phase 2）。
    if matches!(
        decision,
        Ok(cc_panes_core::services::UnattendedPermissionDecision::NoDecision)
    ) {
        if let Some((worker, leader_id, tool_name, tool_input)) =
            worker_permissions::route_to_leader(
                &state,
                &session_id,
                &route_cli_tool,
                &route_payload,
            )
        {
            let request_id = worker_permissions::hold(&leader_id);
            let text = worker_permissions::leader_notice_text(
                &request_id,
                &worker,
                &tool_name,
                &tool_input,
            );
            if worker_supervision::notify_leader(
                &CollabCtx::from_app_state(&state),
                &leader_id,
                &worker,
                text,
            )
            .await
            .is_ok()
            {
                info!(worker_id = %worker.id, request_id, tool_name, "permission request held for leader");
                return (
                    StatusCode::ACCEPTED,
                    Json(serde_json::json!({ "held": true, "requestId": request_id })),
                )
                    .into_response();
            }
        }
    }

    let response =
        task_queue_permission_http_response(&headers, &state.token.current(), || decision);
    debug!(
        session_id = %session_id,
        status = response.status().as_u16(),
        "permission request decision completed"
    );
    response
}

pub async fn handle_hook_event(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<HookEventRequest>,
) -> impl IntoResponse {
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }

    // 把字符串事件名翻译为 CcPaneEvent 枚举
    let event = match parse_cc_pane_event(&req.cc_pane_event) {
        Some(e) => e,
        None => {
            warn!(event = %req.cc_pane_event, "REST::hook_event: unknown cc-pane event");
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!(ApiError {
                    error: format!("unknown cc-pane event: {}", req.cc_pane_event)
                })),
            );
        }
    };

    // 重负载命令台账（docs/107 P2b）：Bash 的 ToolBefore/ToolAfter 在状态机之前入队。
    // 微秒级 try_send，不等 SQLite；recorder 未起（极早期）时直接跳过。
    if let Some(recorder) = state.late_services.heavy_command_recorder.get() {
        recorder.record_hook_event(&req.pty_session_id, &event, &req.payload);
    }

    // 转录目录自动发现：hook 带的 transcript_path 告诉我们这个 CLI 实际把会话记录写在哪
    // （reclaude / 自定义 CLAUDE_CONFIG_DIR / CODEX_HOME），会话索引据此补扫，侧栏才拿得到标题。
    let turn = crate::session_prompt::read_hook_turn(
        state.local_terminal_service.cli_registry(),
        &state.launch_history_service,
        &req.pty_session_id,
        &req.payload,
    );
    if let Some(path) = turn.transcript_path.as_deref() {
        if let Some(index) = state.late_services.session_index.get() {
            index.learn_transcript_path(path);
        }
    }

    // 工作台（docs/118 §4/§7.8）：prompt 建任务 / 记轮次，`/clear` 切段。
    if matches!(event, cc_cli_adapters::CcPaneEvent::PromptBefore) {
        note_submitted_prompt(&state, &req.pty_session_id, &turn, &req.payload);
    } else {
        feed_workbench(&state, &req.pty_session_id, &event, &turn, &req.payload);
    }
    if let (cc_cli_adapters::CcPaneEvent::TurnEnd, Some(reply)) = (&event, &turn.last_reply) {
        state
            .session_state_machine
            .note_last_reply(&req.pty_session_id, reply.clone());
    }

    let (from, to) = state.session_state_machine.on_event(
        &req.pty_session_id,
        &event,
        req.task_binding_id.clone(),
        &req.payload,
    );

    state.ui.observe_hook(
        &req.pty_session_id,
        &req.cc_pane_event,
        req.task_binding_id.as_deref(),
        &req.payload,
    );
    debug!(
        pty_session_id = %req.pty_session_id,
        event = %req.cc_pane_event,
        from = ?from,
        to = ?to,
        "REST::hook_event processed"
    );

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "success": true,
            "ptySessionId": req.pty_session_id,
            "from": from,
            "to": to,
        })),
    )
}

/// 提交了一条 prompt：只有人说的才记（侧栏「最后提示」、气泡、通知卡「你的输入」、工作台轮次）。
///
/// 后台任务通知等也会触发这个 hook，载荷里没有来源，要等 hook 返回后转录落盘才知道
/// （见 `PromptOriginProbe`），所以放到响应之后核对，通常晚 50–160ms。没有线索可核对时当场记。
fn note_submitted_prompt(
    state: &AppState,
    pty_session_id: &str,
    turn: &HookTurnInfo,
    payload: &serde_json::Value,
) {
    use crate::session_prompt::{hook_prompt_is_injected, PromptOriginProbe};
    let record = |state: &AppState,
                  pty_session_id: &str,
                  turn: &HookTurnInfo,
                  payload: &serde_json::Value| {
        record_live_prompt(state, pty_session_id, turn);
        feed_workbench(
            state,
            pty_session_id,
            &cc_cli_adapters::CcPaneEvent::PromptBefore,
            turn,
            payload,
        );
    };
    if hook_prompt_is_injected(turn) {
        return;
    }
    let Some(probe) = PromptOriginProbe::from_hook_turn(turn) else {
        record(state, pty_session_id, turn, payload);
        return;
    };
    let (state, pty_session_id) = (state.clone(), pty_session_id.to_string());
    let (turn, payload) = (turn.clone(), payload.clone());
    tokio::spawn(async move {
        if probe.is_human().await {
            record(&state, &pty_session_id, &turn, &payload);
        } else {
            debug!(%pty_session_id, "hook_event: prompt was not written by the user, skipped");
        }
    });
}

/// 工作台输入：hook 是唯一可信来源（不读终端文本）。失败只记日志，不影响 hook 主链路。
fn feed_workbench(
    state: &AppState,
    pty_session_id: &str,
    event: &cc_cli_adapters::CcPaneEvent,
    turn: &HookTurnInfo,
    payload: &serde_json::Value,
) {
    use cc_cli_adapters::CcPaneEvent;
    let Some(workbench) = state.late_services.workbench.get() else {
        return;
    };
    let result = match event {
        CcPaneEvent::PromptBefore => {
            let prompt = crate::session_prompt::prompt_from_hook_turn(turn);
            workbench
                .note_prompt(pty_session_id, prompt.as_deref())
                .map(|_| ())
        }
        CcPaneEvent::SessionInit
            if payload.get("source").and_then(serde_json::Value::as_str) == Some("clear") =>
        {
            workbench.note_session_cleared(pty_session_id).map(|_| ())
        }
        _ => Ok(()),
    };
    if let Err(error) = result {
        warn!(%error, pty_session_id, "[workbench] hook feed failed");
    }
    let tracks_transcript = matches!(
        event,
        CcPaneEvent::PromptBefore | CcPaneEvent::TurnEnd | CcPaneEvent::WaitingInput
    );
    if tracks_transcript {
        if let Some(path) = turn.transcript_path.as_deref() {
            if let Err(error) = workbench.note_transcript_path(pty_session_id, path) {
                warn!(%error, pty_session_id, "[workbench] transcript path update failed");
            }
        }
    }
}

/// 用户刚提交的输入：落库（侧栏「最后提示」）并实时推给布局条气泡。
pub(crate) fn record_live_prompt(state: &AppState, pty_session_id: &str, turn: &HookTurnInfo) {
    let Some(prompt) = crate::session_prompt::prompt_from_hook_turn(turn) else {
        return;
    };
    if let Err(error) = state
        .launch_history_service
        .update_last_prompt_by_pty_session_id(pty_session_id, &prompt)
    {
        debug!(%pty_session_id, %error, "hook_event: persist last prompt failed");
    }
    emit_last_prompt(state.ui.as_ref(), pty_session_id, &prompt);
}

pub fn emit_last_prompt(ui: &dyn ports::OrchestratorUi, pty_session_id: &str, prompt: &str) {
    if ui.emits_allowed() {
        let _ = ui.emit(
            events::SESSION_LAST_PROMPT,
            &serde_json::json!({ "ptySessionId": pty_session_id, "prompt": prompt }),
        );
    }
}

fn parse_cc_pane_event(name: &str) -> Option<cc_cli_adapters::CcPaneEvent> {
    // 与 OSC 通道共用同一份事件名映射，避免两处各自维护静默漏事件
    cc_panes_core::services::session_state_machine::parse_cc_pane_event_name(name)
}

pub async fn handle_session_started(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<SessionStartedRequest>,
) -> impl IntoResponse {
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }

    if !check_rate_limit(&state.last_request_times, RestEndpoint::SessionStarted) {
        warn!("REST::session_started rate limit exceeded");
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!(ApiError {
                error: "Rate limit exceeded".to_string()
            })),
        );
    }

    // 来源优先级在仓库层裁决（hook 不覆盖 manual）；广播落库后的值，不是请求里的值。
    let update_result = state
        .launch_history_service
        .update_session_started_with_result(
            &req.launch_id,
            &req.pty_session_id,
            &req.resume_session_id,
            &req.cli_tool,
            &req.runtime_kind,
            req.wsl_distro.as_deref(),
            req.cwd.as_deref(),
        );

    match update_result {
        Ok(Some(stored)) => {
            let record_id = stored.record_id;
            if stored.resume_session_id != req.resume_session_id {
                info!(
                    launch_id = %req.launch_id,
                    stored_source = ?stored.resume_source,
                    "REST::session_started kept the higher-priority resume id"
                );
            }
            let _ = state.ui.emit(
                events::HISTORY_UPDATED,
                &session_started_history_payload(
                    record_id,
                    &req,
                    &stored.resume_session_id,
                    stored.resume_source.as_deref(),
                ),
            );
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "success": true,
                    "recordId": record_id,
                })),
            )
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!(ApiError {
                error: format!("Launch '{}' not found", req.launch_id)
            })),
        ),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!(ApiError { error })),
        ),
    }
}

/// `/clear` invalidates only the identity observed by that SessionEnd hook.
/// Repository CAS prevents a delayed old clear from erasing a newer identity.
pub async fn handle_session_identity_cleared(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<SessionIdentityClearedRequest>,
) -> impl IntoResponse {
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }
    if req.launch_id.trim().is_empty()
        || req.pty_session_id.trim().is_empty()
        || req.old_resume_session_id.trim().is_empty()
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!(ApiError {
                error: "launchId, ptySessionId and oldResumeSessionId are required".to_string()
            })),
        );
    }
    match state
        .launch_history_service
        .clear_session_identity_by_pty_if_matches(&req.pty_session_id, &req.old_resume_session_id)
    {
        Ok(record_id) => {
            if let Some(record_id) = record_id {
                let _ = state.ui.emit(
                    events::HISTORY_UPDATED,
                    &session_identity_cleared_history_payload(record_id, &req),
                );
            }
            (
                StatusCode::OK,
                Json(serde_json::json!({ "success": true, "cleared": record_id.is_some() })),
            )
        }
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!(ApiError { error })),
        ),
    }
}

pub fn unix_time_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_queue_ownership_never_returns_an_unattended_allow() {
        use cc_panes_core::services::UnattendedPermissionDecision::*;
        use std::cell::Cell;
        let allowed = Cell::new(false);
        let check = || allowed.get();
        assert_eq!(
            unattended_while_owned(check, || panic!("must not record without authority")).unwrap(),
            NoDecision
        );
        for decision in [AllowNew, AllowExisting] {
            allowed.set(true);
            assert_eq!(
                unattended_while_owned(check, || Ok(decision)).unwrap(),
                decision
            );
            assert_eq!(
                unattended_while_owned(check, || {
                    allowed.set(false);
                    Ok(decision)
                })
                .unwrap(),
                NoDecision
            );
        }
    }

    #[tokio::test]
    async fn task_queue_permission_request_http_contract_requires_bearer_and_exact_allow() {
        use cc_panes_core::services::UnattendedPermissionDecision;

        let unauthorized = task_queue_permission_http_response(
            &HeaderMap::new(),
            "secret",
            || -> std::result::Result<UnattendedPermissionDecision, String> {
                panic!("unauthorized requests must not reach the responder")
            },
        );
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer secret".parse().unwrap());
        for decision in [
            UnattendedPermissionDecision::AllowNew,
            UnattendedPermissionDecision::AllowExisting,
        ] {
            let response = task_queue_permission_http_response(&headers, "secret", || {
                Ok::<_, String>(decision)
            });
            assert_eq!(response.status(), StatusCode::OK);
            let body = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .expect("allow response body");
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                serde_json::json!({
                    "hookSpecificOutput": {
                        "decision": { "behavior": "allow" }
                    }
                })
            );
        }
    }

    #[test]
    fn task_queue_permission_request_http_contract_maps_no_decision_and_errors_to_204() {
        use cc_panes_core::services::UnattendedPermissionDecision;

        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer secret".parse().unwrap());

        let no_decision = task_queue_permission_http_response(&headers, "secret", || {
            Ok::<_, String>(UnattendedPermissionDecision::NoDecision)
        });
        assert_eq!(no_decision.status(), StatusCode::NO_CONTENT);

        let error = task_queue_permission_http_response(&headers, "secret", || {
            Err::<UnattendedPermissionDecision, _>("repository unavailable".to_string())
        });
        assert_eq!(error.status(), StatusCode::NO_CONTENT);
    }
}
