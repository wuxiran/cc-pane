//! One live adapter session: JSON-RPC framing, request bookkeeping, state and events.
use super::*;
use tokio::io::AsyncWriteExt;

impl AcpChatSession {
    pub(super) async fn snapshot(&self) -> AcpChatSnapshot {
        self.snapshot.read().await.clone()
    }

    async fn write_line(&self, value: &Value) -> AppResult<()> {
        let mut encoded = serde_json::to_vec(value).map_err(|error| {
            AppError::coded(
                "ACP_SERIALIZE_FAILED",
                format!("Unable to encode ACP message: {error}"),
            )
        })?;
        // serde_json escapes newlines inside strings; keep the frame guard so
        // a serializer change can never break the ndjson framing.
        if encoded.contains(&b'\n') || encoded.contains(&b'\r') {
            return Err(AppError::coded(
                "ACP_INVALID_FRAME",
                "ACP message contains an unframed line delimiter",
            ));
        }
        encoded.push(b'\n');
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(&encoded).await.map_err(|error| {
            AppError::coded(
                "ACP_WRITE_FAILED",
                format!("Unable to write to ACP agent: {error}"),
            )
        })?;
        stdin.flush().await.map_err(|error| {
            AppError::coded(
                "ACP_WRITE_FAILED",
                format!("Unable to flush ACP agent input: {error}"),
            )
        })
    }

    /// Send a JSON-RPC request and await its response without a deadline.
    /// Prompt turns are legitimately long-running; callers that need a
    /// deadline wrap this in `tokio::time::timeout`.
    pub(super) async fn request(&self, method: &str, params: Value) -> AppResult<Value> {
        Self::receive_response(method, self.send_request(method, params).await?).await
    }

    /// Finish writing before releasing turn_control; cancellation must never
    /// reach the adapter ahead of the prompt whose turn it is cancelling.
    pub(super) async fn send_request(
        &self,
        method: &str,
        params: Value,
    ) -> AppResult<oneshot::Receiver<PendingResult>> {
        let id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().await.insert(id, sender);

        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if let Err(error) = self.write_line(&message).await {
            self.pending.lock().await.remove(&id);
            return Err(error);
        }

        Ok(receiver)
    }

    pub(super) async fn receive_response(
        method: &str,
        receiver: oneshot::Receiver<PendingResult>,
    ) -> AppResult<Value> {
        Self::decode_response(method, receiver.await)
    }

    pub(super) fn decode_response(
        method: &str,
        received: Result<PendingResult, oneshot::error::RecvError>,
    ) -> AppResult<Value> {
        match received {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(rpc_error)) => {
                // ACP 保留错误码：-32000 = auth_required（handshake 据此走 authenticate）。
                let code = match rpc_error.get("code").and_then(Value::as_i64) {
                    Some(JSONRPC_AUTH_REQUIRED) => "ACP_AUTH_REQUIRED",
                    _ => "ACP_AGENT_ERROR",
                };
                Err(AppError::coded(
                    code,
                    format!(
                        "ACP agent rejected '{method}': {}",
                        rpc_error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown error")
                    ),
                ))
            }
            Err(_) => Err(AppError::coded(
                "ACP_PROCESS_EXITED",
                format!("ACP agent exited before responding to '{method}'"),
            )),
        }
    }

    pub(super) async fn notify(&self, method: &str, params: Value) -> AppResult<()> {
        self.write_line(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
        .await
    }

    pub(super) async fn respond(&self, id: &Value, result: Result<Value, Value>) -> AppResult<()> {
        let message = match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
        };
        self.write_line(&message).await
    }

    pub(super) async fn complete_pending_with_error(&self, message: &str) {
        let pending = {
            let mut pending = self.pending.lock().await;
            std::mem::take(&mut *pending)
        };
        for (_, sender) in pending {
            let _ = sender.send(Err(json!({"message": message})));
        }
        self.pending_permissions.clear().await;
        self.pending_elicitations.clear().await;
    }

    /// Answer every outstanding permission request with `cancelled`, as the
    /// spec requires after `session/cancel`.
    pub(super) async fn cancel_pending_permissions(&self) {
        let errors = self
            .pending_permissions
            .cancel_all(|id| async move {
                let outcome = json!({"outcome": {"outcome": "cancelled"}});
                self.respond(&id, Ok(outcome)).await
            })
            .await;
        for error in errors {
            debug!(chat_id = %self.chat_id, error = %error, "failed to cancel ACP permission request");
        }
    }

    pub(super) async fn mark_finished(
        &self,
        phase: AcpChatPhase,
        exit_code: Option<i32>,
        error: Option<String>,
    ) -> bool {
        let mut snapshot = self.snapshot.write().await;
        if matches!(snapshot.phase, AcpChatPhase::Exited | AcpChatPhase::Failed) {
            return false;
        }
        snapshot.phase = phase;
        snapshot.exit_code = exit_code;
        snapshot.error = error;
        true
    }

    /// 当前生效的自动放行集合：本回合覆盖优先，否则会话级设置。
    pub(super) fn effective_auto_approve(&self) -> Vec<String> {
        if let Some(kinds) = self
            .turn_auto_approve
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            return kinds;
        }
        self.auto_approve_kinds
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(super) fn set_turn_auto_approve(&self, kinds: Option<Vec<String>>) {
        *self
            .turn_auto_approve
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = kinds;
    }

    pub(super) fn rate_limits(&self) -> std::sync::MutexGuard<'_, usage_limit::ClaudeRateLimit> {
        self.rate_limit
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) async fn set_phase(&self, phase: AcpChatPhase) {
        let mut snapshot = self.snapshot.write().await;
        if matches!(snapshot.phase, AcpChatPhase::Exited | AcpChatPhase::Failed) {
            return;
        }
        snapshot.phase = phase;
    }

    pub(super) async fn push_stderr_line(&self, line: String) {
        let mut tail = self.stderr_tail.lock().await;
        if tail.len() == STDERR_TAIL_LINES {
            tail.pop_front();
        }
        tail.push_back(line);
    }

    pub(super) async fn stderr_tail(&self) -> String {
        self.stderr_tail
            .lock()
            .await
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(super) fn emit(&self, kind: &str, payload: Value) {
        self.record_event(kind, &payload);
        self.emit_live(kind, payload);
    }

    pub(super) fn emit_live(&self, kind: &str, payload: Value) {
        let event = AcpChatEvent {
            chat_id: self.chat_id.clone(),
            kind: kind.to_string(),
            payload,
        };
        if !self.event_tap.send(&event) {
            return;
        }
        if let Err(error) = self.app.emit(ACP_CHAT_EVENT, json!(event)) {
            debug!(chat_id = %self.chat_id, error = %error, "ACP chat event emit failed");
        }
    }

    pub(super) async fn emit_state(&self) {
        let snapshot = self.snapshot().await;
        self.emit(
            "state",
            serde_json::to_value(&snapshot).unwrap_or(Value::Null),
        );
    }
}
