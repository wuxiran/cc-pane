use super::*;

impl Session {
    pub(super) async fn replay(&self, response: &Value) -> AppResult<()> {
        let thread = self.thread_id().await?;
        self.emit(
            "history_replay",
            json!({"phase":"begin","acpSessionId":thread}),
        );
        let result = self.history_turns(response).await;
        match result {
            Ok(turns) => {
                for turn in turns {
                    for item in turn["items"].as_array().into_iter().flatten() {
                        self.replay_item(item).await;
                    }
                }
                self.emit(
                    "history_replay",
                    json!({"phase":"commit","acpSessionId":thread}),
                );
                Ok(())
            }
            Err(error) => {
                self.emit(
                    "history_replay",
                    json!({"phase":"abort","acpSessionId":thread}),
                );
                Err(error)
            }
        }
    }
    async fn history_turns(&self, response: &Value) -> AppResult<Vec<Value>> {
        let turns = response
            .pointer("/thread/turns")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if response
            .pointer("/thread/historyMode")
            .and_then(Value::as_str)
            != Some("paginated")
            && response
                .get("turnsBackwardsCursor")
                .is_none_or(Value::is_null)
        {
            return Ok(turns);
        }
        let thread = self.thread_id().await?;
        let mut params = json!({"threadId":thread,"sortDirection":"asc","itemsView":"full","limit":100,"cursor":null});
        let mut result = Vec::new();
        for _ in 0..=20_000 {
            let page = self.turns_page(&mut params).await?;
            result.extend(page["data"].as_array().into_iter().flatten().cloned());
            if result.len() > 20_000 {
                return Err(AppError::from(
                    "Thread history exceeds the safe replay limit",
                ));
            }
            let next = page["nextCursor"].clone();
            if next.is_null() {
                return Ok(result);
            }
            if next == params["cursor"] {
                return Err(AppError::from("Codex returned a repeated history cursor"));
            }
            params["cursor"] = next;
        }
        Err(AppError::from("Thread history exceeds pagination limit"))
    }

    /// 取一页回合。回复超过单帧上限就减小 `limit`（留给后面的页沿用）；只剩一个回合还
    /// 放不下时，这一页的图片换成引用。
    pub(super) async fn turns_page(&self, params: &mut Value) -> AppResult<Value> {
        let mut attempt = params.clone();
        loop {
            match self
                .client
                .request("thread/turns/list", attempt.clone())
                .await
            {
                Ok(page) if page["data"].is_array() => return Ok(page),
                Ok(_) => return Err(AppError::from("Codex returned an invalid turn list")),
                Err(error) if error.code() == Some("CODEX_APP_SERVER_FRAME_TOO_LARGE") => {
                    let limit = attempt["limit"].as_u64().unwrap_or(1);
                    if limit > 1 {
                        attempt["limit"] = json!(limit / 2);
                        params["limit"] = json!(limit / 2);
                    } else if attempt["deferImages"] != true {
                        attempt["deferImages"] = json!(true);
                    } else {
                        return Err(error);
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }
    async fn replay_item(&self, item: &Value) {
        match item["type"].as_str() {
            Some("userMessage") => {
                for update in protocol::history_user_updates(item) {
                    self.emit_update(update).await;
                }
            }
            Some("agentMessage" | "plan" | "reasoning") => self.complete_text(item).await,
            _ => {
                if let Some(update) = protocol::item_update(item, true) {
                    self.emit_update(update).await;
                }
            }
        }
    }
}
