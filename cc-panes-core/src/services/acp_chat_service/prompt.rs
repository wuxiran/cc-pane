//! Submitting prompts, cancelling them and finishing a turn.
use super::*;

impl AcpChatService {
    /// Submit a prompt as ACP ContentBlock array (text / image / resource_link).
    /// Returns immediately; the turn streams through `session/update` events
    /// and finishes with a `turn_ended` event.
    pub async fn prompt(self: &Arc<Self>, chat_id: &str, blocks: Vec<Value>) -> AppResult<()> {
        self.prompt_from(chat_id, blocks, UserPrompt::desktop())
            .await
    }

    /// 同 `prompt`，但带上 prompt 的身份与来源（进 `user_prompt` 事件）。
    pub async fn prompt_from(
        self: &Arc<Self>,
        chat_id: &str,
        blocks: Vec<Value>,
        user: UserPrompt,
    ) -> AppResult<()> {
        let work = self.admit_work()?;
        let admission = self.admission(chat_id, None, user);
        if let Some(session) = self.native_session(chat_id).await {
            if let (Some(id), Some(text)) = (
                session.snapshot().await.acp_session_id,
                blocks
                    .iter()
                    .filter_map(|block| block["text"].as_str())
                    .find(|text| !handoff::is_handoff_context(text)),
            ) {
                self.note_chat_title(&id, text);
            }
            let (ack, accepted) = oneshot::channel();
            tokio::spawn(async move {
                let _work = work;
                match session.admit(blocks, admission).await {
                    Ok(done) => {
                        let _ = ack.send(Ok(()));
                        let _ = done.await;
                    }
                    Err(error) => {
                        let _ = ack.send(Err(error));
                    }
                }
            });
            return accepted
                .await
                .map_err(|error| AppError::from(error.to_string()))?;
        }
        let service = self.clone();
        let session = self.session(chat_id).await?;
        let (ack, accepted) = oneshot::channel();
        tokio::spawn(async move {
            let _work = work;
            match service.prepare_turn(session, blocks, admission).await {
                Ok((session, response)) => {
                    let _ = ack.send(Ok(()));
                    let _ = run_turn(&session, response).await;
                }
                Err(error) => {
                    let _ = ack.send(Err(error));
                }
            }
        });
        accepted
            .await
            .map_err(|error| AppError::from(error.to_string()))?
    }

    /// Dropping a timeout waiter must not abandon admission or durable finalization.
    pub async fn prompt_and_wait(
        self: &Arc<Self>,
        chat_id: &str,
        blocks: Vec<Value>,
    ) -> AppResult<String> {
        self.prompt_and_wait_from(chat_id, blocks, None, UserPrompt::desktop())
            .await
    }

    /// 同 `prompt_and_wait`，但「检查就绪 → 占回合 → 广播公告」是一个原子动作：
    /// 回合进行中（例如界面里刚发了一条）直接拒绝 `ACP_TURN_IN_PROGRESS`，
    /// 不会先广播再失败。外部提交（Bot / IM）走这里。
    pub async fn prompt_and_wait_announced(
        self: &Arc<Self>,
        chat_id: &str,
        blocks: Vec<Value>,
        announce: Option<PromptAnnouncement>,
    ) -> AppResult<String> {
        self.prompt_and_wait_from(chat_id, blocks, announce, UserPrompt::desktop())
            .await
    }

    /// 同 `prompt_and_wait_announced`，并指明 prompt 身份与来源（Bot / IM 外部提交）。
    pub async fn prompt_and_wait_from(
        self: &Arc<Self>,
        chat_id: &str,
        blocks: Vec<Value>,
        announce: Option<PromptAnnouncement>,
        user: UserPrompt,
    ) -> AppResult<String> {
        self.prompt_and_wait_with(chat_id, blocks, announce, user, None)
            .await
    }

    /// 同 `prompt_and_wait_from`，并给**本回合**一个自动放行集合（Bot 组网远程策略）：
    /// 只罩住被接纳的这一回合，随回合结束失效，会话级设置不动。
    pub async fn prompt_and_wait_with(
        self: &Arc<Self>,
        chat_id: &str,
        blocks: Vec<Value>,
        announce: Option<PromptAnnouncement>,
        user: UserPrompt,
        auto_approve_override: Option<Vec<String>>,
    ) -> AppResult<String> {
        let work = self.admit_work()?;
        let admission = self
            .admission(chat_id, announce, user)
            .with_auto_approve_override(auto_approve_override);
        if let Some(session) = self.native_session(chat_id).await {
            return tokio::spawn(async move {
                let _work = work;
                session
                    .admit(blocks, admission)
                    .await?
                    .await
                    .map_err(|error| AppError::from(error.to_string()))?
            })
            .await
            .map_err(|error| AppError::from(error.to_string()))?;
        }
        let service = self.clone();
        let session = self.session(chat_id).await?;
        tokio::spawn(async move {
            let _work = work;
            let (session, response) = service.prepare_turn(session, blocks, admission).await?;
            run_turn(&session, response).await
        })
        .await
        .map_err(|error| AppError::from(error.to_string()))?
    }

    /// Cancel the in-flight turn. The agent responds to the outstanding
    /// `session/prompt` with `cancelled`, which ends the turn on our side.
    pub async fn cancel(&self, chat_id: &str) -> AppResult<()> {
        if let Some(session) = self.native_session(chat_id).await {
            return session.cancel().await;
        }
        let session = self.session(chat_id).await?;
        let _turn = session.turn_control.lock().await;
        if session.snapshot.read().await.phase != AcpChatPhase::Generating {
            return Ok(());
        }
        let acp_session_id = session
            .snapshot
            .read()
            .await
            .acp_session_id
            .clone()
            .ok_or_else(|| {
                AppError::coded(
                    "ACP_SESSION_NOT_READY",
                    "ACP session has not finished starting",
                )
            })?;
        session.turn_cancelled.store(true, Ordering::Release);
        session.cancel_pending_permissions().await;
        session.mark_run_cancel_requested();
        elicitation::cancel_all(&session).await;
        session
            .notify("session/cancel", json!({"sessionId": acp_session_id}))
            .await
    }
}

/// 跑一个完整回合：request → 相位复位 → turn_ended 事件。返回 stopReason，
/// 协议层拒绝时返回 Err（进程退出的终态由 read loop 负责）。
pub(super) async fn run_turn(
    session: &Arc<AcpChatSession>,
    response: turn::TurnResponse,
) -> AppResult<String> {
    let mut limit = None;
    let result = match response {
        Ok(receiver) => {
            let received = receiver.await;
            if let Ok(Err(error)) = &received {
                limit = session.rate_limits().classify(error);
            }
            AcpChatSession::decode_response("session/prompt", received)
        }
        Err(error) => Err(error),
    };
    // Completion cannot overwrite a newly admitted turn or overtake cancel.
    let _turn = session.turn_control.lock().await;
    // 回合级权限覆盖随回合结束失效（下一回合在 turn_control 下才可能挂新的）。
    session.set_turn_auto_approve(None);
    elicitation::cancel_all(session).await;
    let engine_id = session.snapshot.read().await.engine_id.clone();
    match result {
        Ok(response) => Ok(complete_turn(session, engine_id, &response).await),
        Err(error) => {
            let limit = limit.filter(|_| !session.run_cancel_requested());
            fail_turn(session, engine_id, &error, limit).await;
            Err(error)
        }
    }
}

/// Caller holds turn_control.
async fn complete_turn(session: &AcpChatSession, engine_id: String, response: &Value) -> String {
    let stop_reason = response
        .get("stopReason")
        .and_then(Value::as_str)
        .unwrap_or("end_turn")
        .to_string();
    session.record_event("turn_ended", &json!({"stopReason": stop_reason}));
    session
        .finish_recorded_turn(if stop_reason == "cancelled" {
            "cancelled"
        } else {
            "completed"
        })
        .await;
    session.set_phase(AcpChatPhase::Ready).await;
    session.emit("turn_ended", json!({"stopReason": stop_reason}));
    session.emit_state().await;
    notify_turn_end(session, engine_id, stop_reason.clone(), false);
    stop_reason
}

/// Caller holds turn_control.
async fn fail_turn(
    session: &AcpChatSession,
    engine_id: String,
    error: &AppError,
    limit: Option<Value>,
) {
    // Process-exit already emitted a terminal state; only a
    // protocol-level rejection needs surfacing here.
    let ended = usage_limit::attach(
        json!({"stopReason": "error", "error": error.to_string()}),
        limit,
    );
    session.record_event("turn_ended", &ended);
    session.finish_recorded_turn("failed").await;
    session.set_phase(AcpChatPhase::Ready).await;
    session.emit("turn_ended", ended);
    session.emit_state().await;
    notify_turn_end(session, engine_id, error.to_string(), true);
}

fn notify_turn_end(session: &AcpChatSession, engine_id: String, detail: String, is_error: bool) {
    // Automations 的 headless 会话不打扰（结果进运行历史）。
    if session.chat_id.starts_with("auto-") {
        return;
    }
    if let Some(notifier) = session
        .turn_notifier
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
    {
        notifier(AcpTurnNotice {
            chat_id: session.chat_id.clone(),
            engine_id,
            detail,
            is_error,
        });
    }
}
