//! 会话路由：状态、输入、尺寸、资源策略、认领快照与终止。

use super::*;

fn summarize_terminal_input(data: &str) -> serde_json::Value {
    serde_json::json!({ "charCount": data.chars().count(), "utf8Bytes": data.len() })
}

pub(super) async fn list_sessions(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<Vec<SessionStatusInfo>>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    let statuses = config
        .terminal_backend()
        .get_all_status()
        .map_err(internal_error)?;
    Ok(Json(statuses))
}

pub(super) async fn get_terminal_flow_diagnostics(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<
    Json<Option<cc_panes_core::services::terminal_output_flow::OutputFlowDiagnostics>>,
    (StatusCode, Json<serde_json::Value>),
> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    Ok(Json(
        config.terminal_backend().get_terminal_flow_diagnostics(&id),
    ))
}

/// 会话实际用的启动程序与配置目录；没有这份信息的会话返回 `null`。
pub(super) async fn get_session_launch_env(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<
    Json<Option<cc_panes_core::services::terminal_service::SessionLaunchEnv>>,
    (StatusCode, Json<serde_json::Value>),
> {
    authorize(&headers, config.token())?;
    Ok(Json(config.terminal_backend().get_session_launch_env(&id)))
}

/// 脱敏网关的会话统计（docs/117）。不经网关的会话返回 `null`；旧 daemon 无此路由（404）。
pub(super) async fn get_redaction_stats(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<
    Json<Option<cc_panes_core::services::redact_gateway::RedactionStats>>,
    (StatusCode, Json<serde_json::Value>),
> {
    authorize(&headers, config.token())?;
    Ok(Json(config.terminal_backend().get_redaction_stats(&id)))
}

/// 启动前预检（docs/117）：立刻重读设置，回答「开关是否已开」。app 据此确认 daemon
/// 不会拿旧值直连；旧 daemon 没有这条路由（404），app 会拒绝启动。
pub(super) async fn prepare_redact_gateway(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let enabled = config
        .force_reload_settings()
        .is_some_and(|settings| settings.get_settings().privacy.redact_gateway);
    Ok(Json(serde_json::json!({
        "supported": true,
        "enabled": enabled,
        "running": cc_panes_core::services::redact_gateway::RedactGateway::global().is_running(),
    })))
}

pub(super) async fn get_session_status(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<SessionStatusInfo>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    config.touch_session(&id);
    let status = config
        .terminal_backend()
        .get_session_status(&id)
        .map_err(internal_error)?;
    status
        .map(Json)
        .ok_or_else(|| not_found("Session not found"))
}

pub(super) async fn find_session_by_launch(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(launch_id): Path<String>,
) -> Result<Json<FindByLaunchResponse>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let session_id = config
        .terminal_backend()
        .find_session_id_by_launch_id(&launch_id)
        .map_err(internal_error)?;
    session_id
        .map(|session_id| Json(FindByLaunchResponse { session_id }))
        .ok_or_else(|| not_found("No session for launch id"))
}

pub(super) async fn hook_status(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<HookStatusRequest>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    config
        .terminal_backend()
        .apply_hook_status(&id, req.status)
        .map_err(internal_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// 对运行中的会话重新下发资源策略（0.12.22 资源管理器三态）。
/// 会话不存在 → 结构化 404（客户端据 code 区分"会话没了"与"daemon 太旧没路由"）。
pub(super) async fn set_resource_policy(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(policy): Json<SessionResourcePolicy>,
) -> Result<Json<ResourcePolicyStatus>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let backend = config.terminal_backend_arc();
    let status = terminal_io(move || backend.set_resource_policy(&id, policy))
        .await
        .map_err(app_error)?;
    Ok(Json(status))
}

/// 树内存回落后清 Job 内存越线告警（0.12.22 W5）。app 侧的采样器 / 资源管理器判定回落，
/// 告警与水位却在 daemon 进程里，所以要一条路由。回 `{"cleared":bool}`。
pub(super) async fn clear_job_memory_warning(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let backend = config.terminal_backend_arc();
    let cleared = terminal_io(move || backend.clear_job_memory_warning(&id))
        .await
        .map_err(app_error)?;
    Ok(Json(serde_json::json!({ "cleared": cleared })))
}

pub(super) async fn resize_session(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<ResizeRequest>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    ensure_may_write(&config, &id, &headers)?;
    config.touch_session(&id);
    drop(_visibility);
    terminal_io(move || config.terminal_backend().resize(&id, req.cols, req.rows))
        .await
        .map_err(not_found_from_error)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn get_adoption_snapshot(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<TerminalAdoptionSnapshot>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    let sessions = config
        .terminal_backend()
        .get_all_status()
        .map_err(internal_error)?;
    let live_ids: std::collections::HashSet<&str> = sessions
        .iter()
        .filter(|status| !status.status.is_terminal())
        .map(|status| status.session_id.as_str())
        .collect();
    config.prune_expired_claims();
    config
        .inner
        .session_claims
        .write()
        .retain(|session_id, _| live_ids.contains(session_id.as_str()));
    config
        .inner
        .session_provenance
        .write()
        .retain(|session_id, _| live_ids.contains(session_id.as_str()));
    Ok(Json(TerminalAdoptionSnapshot {
        claims_supported: true,
        daemon_generation: Some(config.inner.started_at),
        owner_instance_id: caller_instance(&headers),
        captured_at_ms: current_epoch_millis(),
        complete: true,
        sessions,
        claims: config.live_session_claims(),
        provenance: config.inner.session_provenance.read().clone(),
    }))
}

pub(super) async fn get_session_provenance(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<TerminalSessionProvenance>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    config
        .inner
        .session_provenance
        .read()
        .get(&id)
        .cloned()
        .map(Json)
        .ok_or_else(|| not_found("Session provenance not found"))
}

pub(super) async fn write_session(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<WriteRequest>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    ensure_may_write(&config, &id, &headers)?;
    tracing::debug!(
        session_id = %id,
        input = %summarize_terminal_input(&req.data),
        "terminal-input.trace daemon.write_session"
    );
    config.touch_session(&id);
    drop(_visibility);
    let paste = req.source.as_deref() == Some("paste");
    terminal_io(move || {
        let backend = config.terminal_backend();
        match req.source.as_deref() {
            Some("system") => backend.write_reply(&id, &req.data),
            Some("paste") => backend.paste_text(&id, &req.data),
            _ => backend.write(&id, &req.data),
        }
    })
    .await
    // 粘贴被拒带错误码，原样回给调用方翻译；其余沿用「会话不存在」。
    .map_err(|error| match error.code() {
        Some(_) if paste => app_error(error),
        _ => not_found_from_error(error),
    })?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn submit_session(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<SubmitRequest>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    ensure_may_write(&config, &id, &headers)?;
    config.touch_session(&id);
    drop(_visibility);
    terminal_io(move || {
        config
            .terminal_backend()
            .submit_text_to_session(&id, &req.text)
    })
    .await
    .map_err(not_found_from_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub(super) struct KillQuery {
    reason: Option<String>,
}

pub(super) async fn kill_session(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<KillQuery>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    // kill 也要过租约闸门（docs/61 评审 #4）：否则任意旧客户端都能杀掉别的实例
    // 正在使用的会话——比输入交错更严重，且不可逆。
    ensure_may_write(&config, &id, &headers)?;
    let reason = KillReason::parse(query.reason.as_deref());
    drop(_visibility);
    let backend = config.terminal_backend_arc();
    let kill_id = id.clone();
    terminal_io(move || backend.kill_with_reason(&kill_id, reason))
        .await
        .map_err(not_found_from_error)?;
    config.remove_session_activity(&id);
    Ok(StatusCode::NO_CONTENT)
}
