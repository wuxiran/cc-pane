//! Ending a session: explicit stop, replacement, application exit and adapter EOF.
use super::*;

impl AcpChatService {
    /// Stop the adapter process and forget the chat. Used by tab close and by
    /// explicit conversation restarts.
    pub async fn stop(&self, chat_id: &str) -> AppResult<()> {
        let _lifecycle = self.lock_chat_lifecycle(chat_id).await;
        self.stop_locked(chat_id).await
    }

    pub(super) async fn stop_locked(&self, chat_id: &str) -> AppResult<()> {
        let native = self.native_sessions.write().await.remove(chat_id.trim());
        if let Some(session) = native {
            session.stop(None).await?;
        }
        let session = {
            let mut sessions = self.sessions.write().await;
            sessions.remove(chat_id.trim())
        };
        let Some(session) = session else {
            return Ok(());
        };
        self.teardown(&session, AcpChatPhase::Exited, None).await;
        Ok(())
    }

    pub(super) async fn teardown(
        &self,
        session: &Arc<AcpChatSession>,
        phase: AcpChatPhase,
        error: Option<String>,
    ) {
        session.mark_run_interrupted();
        // agent 开的终端子进程不能比会话活得长。
        session.terminals.release_all().await;
        let exit_code = session
            .process
            .kill()
            .await
            .ok()
            .and_then(|status| status.code());
        if session.mark_finished(phase, exit_code, error).await {
            session.emit_state().await;
        }
        session
            .complete_pending_with_error("ACP chat session was stopped")
            .await;
        {
            let _turn = session.turn_control.lock().await;
            session.finish_recorded_turn("interrupted").await;
        }
        session.owner.lock().take();
        // Drop the map entry if it still points at this session (start() may
        // have already replaced it).
        let mut sessions = self.sessions.write().await;
        if sessions
            .get(&session.chat_id)
            .is_some_and(|existing| Arc::ptr_eq(existing, session))
        {
            sessions.remove(&session.chat_id);
        }
    }

    /// Stop every adapter during application shutdown.
    pub async fn cleanup_all(&self) {
        let native_ids = self
            .native_sessions
            .read()
            .await
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for id in native_ids {
            if let Err(error) = self.stop(&id).await {
                tracing::warn!(%error,"Failed to stop native Codex session");
            }
        }
        let chat_ids = self
            .sessions
            .read()
            .await
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for chat_id in chat_ids {
            if let Err(error) = self.stop(&chat_id).await {
                warn!(chat_id = %chat_id, error = %error, "failed to stop ACP chat during cleanup");
            }
        }
        if let Err(error) = self.journal.shutdown().await {
            tracing::error!(%error, "Agent journal shutdown failed");
        }
    }
}

pub(super) async fn finish_after_stdout_closed(
    session: Arc<AcpChatSession>,
    stdout_error: Option<String>,
) {
    session.mark_run_interrupted();
    session.terminals.release_all().await;
    let exit_code = session
        .process
        .kill()
        .await
        .ok()
        .and_then(|status| status.code());
    let stderr_tail = session.stderr_tail().await;
    let error = if let Some(stdout_error) = stdout_error {
        Some(stdout_error)
    } else if exit_code.is_some_and(|code| code != 0) {
        if stderr_tail.trim().is_empty() {
            Some(format!(
                "ACP agent exited with code {}",
                exit_code.unwrap_or(-1)
            ))
        } else {
            Some(format!(
                "ACP agent exited with code {}:\n{stderr_tail}",
                exit_code.unwrap_or(-1)
            ))
        }
    } else {
        None
    };
    let phase = if error.is_some() {
        AcpChatPhase::Failed
    } else {
        AcpChatPhase::Exited
    };
    if session.mark_finished(phase, exit_code, error.clone()).await {
        session.emit_state().await;
    }
    session
        .complete_pending_with_error(&error.unwrap_or_else(|| "ACP agent exited".to_string()))
        .await;
    let _turn = session.turn_control.lock().await;
    session.finish_recorded_turn("interrupted").await;
    session.owner.lock().take();
}
