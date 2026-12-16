//! 会话输出、回放快照与画面照片（checkpoint）。

use super::*;

impl TerminalDaemonClient {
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
    pub(super) fn read_recovery_snapshot<T: serde::de::DeserializeOwned>(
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
}
