//! Changing a live session's mode, model, config options and auto-approval.
use super::*;

impl AcpChatService {
    /// Switch the session mode (approval behavior / plan mode / …).
    /// The mode id must come from `modes.availableModes` advertised by the agent.
    pub async fn set_mode(&self, chat_id: &str, mode_id: String) -> AppResult<()> {
        if let Some(session) = self.native_session(chat_id).await {
            return session.set_option("mode", json!(mode_id)).await;
        }
        let session = self.session(chat_id).await?;
        prepared::check_policy_change(&session).await?;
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
        session
            .request(
                "session/set_mode",
                json!({"sessionId": acp_session_id, "modeId": mode_id}),
            )
            .await?;
        {
            let mut snapshot = session.snapshot.write().await;
            if let Some(modes) = snapshot.modes.as_mut() {
                modes["currentModeId"] = json!(mode_id);
            }
            mirror_into_config_options(&mut snapshot, "mode", &json!(mode_id));
        }
        session.emit_state().await;
        Ok(())
    }

    /// Switch the model. Only available when the agent advertised `models`.
    pub async fn set_model(&self, chat_id: &str, model_id: String) -> AppResult<()> {
        if let Some(session) = self.native_session(chat_id).await {
            return session.set_option("model", json!(model_id)).await;
        }
        let session = self.session(chat_id).await?;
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
        session
            .request(
                "session/set_model",
                json!({"sessionId": acp_session_id, "modelId": model_id}),
            )
            .await?;
        {
            let mut snapshot = session.snapshot.write().await;
            if let Some(models) = snapshot.models.as_mut() {
                models["currentModelId"] = json!(model_id);
            }
            mirror_into_config_options(&mut snapshot, "model", &json!(model_id));
        }
        session.emit_state().await;
        Ok(())
    }

    /// Set one session config option (`session/set_config_option`). `config_id`
    /// must come from `configOptions` advertised by the agent. The response carries
    /// the full refreshed list, which becomes the new snapshot state — some
    /// adapters (claude-agent-acp #714) do not follow up with a
    /// `config_option_update`, so the response is the only reliable sync point.
    pub async fn set_config_option(
        &self,
        chat_id: &str,
        config_id: String,
        value: Value,
    ) -> AppResult<()> {
        if let Some(session) = self.native_session(chat_id).await {
            return session.set_option(&config_id, value).await;
        }
        let session = self.session(chat_id).await?;
        prepared::check_policy_change(&session).await?;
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
        let response = session
            .request(
                "session/set_config_option",
                json!({
                    "sessionId": acp_session_id,
                    "configId": config_id,
                    "value": value,
                }),
            )
            .await?;
        {
            let mut snapshot = session.snapshot.write().await;
            match response.get("configOptions").filter(|v| v.is_array()) {
                Some(options) => {
                    apply_config_options(&mut snapshot, options.clone());
                }
                None => {
                    // 没回全表：至少把我们设的值写进去，保证选择器不回弹。
                    if let Some(Value::Array(options)) = snapshot.config_options.as_mut() {
                        for option in options.iter_mut() {
                            if config_option_id(option) == Some(config_id.as_str()) {
                                option["currentValue"] = value.clone();
                            }
                        }
                    }
                }
            }
        }
        session.emit_state().await;
        Ok(())
    }

    /// 会话中改自动放行策略（立即对后续 `session/request_permission` 生效；
    /// 已弹出的审批卡不回收，仍由用户回答）。
    pub async fn set_auto_approve(&self, chat_id: &str, kinds: Vec<String>) -> AppResult<()> {
        if let Some(session) = self.native_session(chat_id).await {
            return session.set_auto_approve(kinds).await;
        }
        let session = self.session(chat_id).await?;
        if !kinds.is_empty() {
            prepared::check_policy_change(&session).await?;
        }
        let kinds: Vec<String> = kinds
            .into_iter()
            .map(|kind| kind.trim().to_string())
            .filter(|kind| !kind.is_empty())
            .collect();
        *session
            .auto_approve_kinds
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = kinds.clone();
        session.snapshot.write().await.auto_approve_kinds = kinds;
        session.emit_state().await;
        Ok(())
    }
}
