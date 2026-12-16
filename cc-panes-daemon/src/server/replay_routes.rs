//! 会话输出、回放快照与画面照片（checkpoint）路由。

use super::*;

pub(super) async fn get_session_output(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<OutputQuery>,
) -> Result<Json<SessionOutput>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    config.touch_session(&id);
    let output = terminal_io(move || {
        config
            .terminal_backend()
            .get_session_output(&id, query.lines.unwrap_or(0))
    })
    .await
    .map_err(not_found_from_error)?;
    Ok(Json(output))
}

pub(super) async fn get_session_snapshot(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<TerminalReplaySnapshot>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    config.touch_session(&id);
    let snapshot = terminal_io(move || config.terminal_backend().get_session_replay_snapshot(&id))
        .await
        .map_err(internal_error)?
        .ok_or_else(|| not_found("Session not found"))?;
    Ok(Json(snapshot))
}

/// checkpoint+delta 结构化恢复快照（M3b-3）。无照片/失效照片时 checkpoint
/// 为 null、delta 为全窗口——前端消费方只有一个形状。
pub(super) async fn get_session_recovery_snapshot(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<
    Json<cc_panes_core::models::TerminalRecoverySnapshot>,
    (StatusCode, Json<serde_json::Value>),
> {
    authorize(&headers, config.token())?;
    config.touch_session(&id);
    let snapshot =
        terminal_io(move || config.terminal_backend().get_session_recovery_snapshot(&id))
            .await
            .map_err(internal_error)?
            .ok_or_else(|| not_found("Session not found"))?;
    Ok(Json(snapshot))
}

/// 前端上传终端画面照片（M3b-2）。
///
/// 写权限过 ensure_may_write（照片影响所有客户端的恢复数据，只读镜像端不得
/// 污染）。拒收以 409 + 结构化 code 返回（幂等：重复上传同锚点 = STALE_ANCHOR）；
/// 会话不存在 404；旧 daemon 无此路由（app 侧 capability 探测点）。
pub(super) async fn upload_session_checkpoint(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(checkpoint): Json<TerminalCheckpoint>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    ensure_may_write(&config, &id, &headers)?;
    config.touch_session(&id);
    let outcome = config
        .terminal_backend()
        .store_session_checkpoint(&id, checkpoint)
        .map_err(not_found_from_error)?;
    match outcome {
        StoreCheckpointOutcome::Accepted { anchor_seq } => Ok(Json(serde_json::json!({
            "accepted": true,
            "anchorSeq": anchor_seq,
        }))),
        rejected => {
            let code = match rejected {
                StoreCheckpointOutcome::RejectedStaleAnchor => "STALE_ANCHOR",
                StoreCheckpointOutcome::RejectedAnchorGap => "ANCHOR_GAP",
                StoreCheckpointOutcome::RejectedFutureAnchor => "FUTURE_ANCHOR",
                StoreCheckpointOutcome::RejectedEpochMismatch => "EPOCH_MISMATCH",
                StoreCheckpointOutcome::RejectedTooLarge => "TOO_LARGE",
                StoreCheckpointOutcome::Accepted { .. } => unreachable!("handled above"),
            };
            Err(json_error(
                StatusCode::CONFLICT,
                code,
                "checkpoint rejected by replay buffer",
            ))
        }
    }
}
