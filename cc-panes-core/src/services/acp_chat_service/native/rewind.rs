//! `thread/revert`：同一线程删掉某个回合及其后的全部历史。
//!
//! 2026-12-30 用 codex 0.179.0 接本地假模型实测：之后的请求里只剩保留的回合，线程 id 不变，
//! 退到第一轮之前也可以。不用 `thread/fork` + `lastTurnId`：那会换线程 id，且不能退到第一轮之前。
//! 界面消息不带原生回合 id，所以从会话末尾往前逐条比对内容，有一条对不上就放弃。
use super::*;
use crate::services::acp_chat_service::rewind::{RewindOutcome, RewindRequest};

const IMAGE: &str = "\u{0}image";

struct NativeMessage {
    turn: String,
    /// 本回合的第一条用户消息；插话进来的是 false。
    opens_turn: bool,
    content: Vec<String>,
    /// 带着交接上下文：删掉它模型就丢了更早的内容，这种情况改走重开会话。
    carries_handoff: bool,
}

impl Session {
    pub(in crate::services::acp_chat_service) async fn rewind(
        &self,
        request: RewindRequest,
    ) -> AppResult<RewindOutcome> {
        let _control = self.control.lock().await;
        // 目标激活时回合之间只空几十毫秒，Codex 马上会自己开下一轮：同样算忙。
        let ready = self.snapshot.read().await.phase == AcpChatPhase::Ready;
        if !ready || self.goal_active().await {
            return Err(AppError::coded(
                "ACP_TURN_IN_PROGRESS",
                "Wait for the current Codex turn before editing an earlier message",
            ));
        }
        let thread = self.thread_id().await?;
        let Some(turn) = self.rewind_target(&thread, &request).await? else {
            return Ok(RewindOutcome::Unsupported);
        };
        if !request.apply {
            return Ok(RewindOutcome::Ready);
        }
        let reply = self
            .client
            .request(
                "thread/revert",
                json!({"threadId":thread,"beforeTurnId":turn}),
            )
            .await;
        match reply {
            Ok(_) => Ok(RewindOutcome::Rewound),
            // 服务端明确拒绝（旧版没有这个方法等）= 没有改动。
            Err(error) if error.code() == Some("CODEX_APP_SERVER_RPC_ERROR") => {
                tracing::info!(%error, "Codex declined to revert the thread");
                Ok(RewindOutcome::Unsupported)
            }
            // 说不准有没有生效：回合已经不在了才算成功。
            Err(error) => match self.has_turn(&thread, &turn).await {
                Ok(false) => Ok(RewindOutcome::Rewound),
                _ => Err(error),
            },
        }
    }

    async fn rewind_target(
        &self,
        thread: &str,
        request: &RewindRequest,
    ) -> AppResult<Option<String>> {
        // 只有分页存储的线程支持 revert；老线程走界面的兜底。
        let state = self
            .client
            .request(
                "thread/read",
                json!({"threadId":thread,"includeTurns":false}),
            )
            .await;
        let state = match state {
            Err(error) if error.code() == Some("CODEX_APP_SERVER_RPC_ERROR") => return Ok(None),
            state => state?,
        };
        if state.pointer("/thread/historyMode").and_then(Value::as_str) != Some("paginated") {
            return Ok(None);
        }
        // 多取一条：没有前一条时要确认线程里也确实没有。
        let native = self
            .last_user_messages(thread, request.messages.len() + 1)
            .await?;
        Ok(match_turn(&native, request))
    }

    /// 最近的 `wanted` 条用户消息（可能多几条），按时间正序。
    async fn last_user_messages(
        &self,
        thread: &str,
        wanted: usize,
    ) -> AppResult<Vec<NativeMessage>> {
        let mut newest_first = Vec::new();
        let mut cursor = Value::Null;
        for _ in 0..400 {
            let page = self.turns_page(thread, &cursor).await?;
            for turn in page["data"].as_array().into_iter().flatten() {
                newest_first.extend(user_messages(turn).into_iter().rev());
            }
            let next = page["nextCursor"].clone();
            if next.is_null() || newest_first.len() >= wanted {
                newest_first.reverse();
                return Ok(newest_first);
            }
            if next == cursor {
                return Err(AppError::from("Codex returned a repeated history cursor"));
            }
            cursor = next;
        }
        Err(AppError::from("Thread history exceeds pagination limit"))
    }

    async fn has_turn(&self, thread: &str, turn: &str) -> AppResult<bool> {
        let mut cursor = Value::Null;
        for _ in 0..400 {
            let page = self.turns_page(thread, &cursor).await?;
            let mut turns = page["data"].as_array().into_iter().flatten();
            if turns.any(|entry| entry["id"] == turn) {
                return Ok(true);
            }
            let next = page["nextCursor"].clone();
            if next.is_null() {
                return Ok(false);
            }
            cursor = next;
        }
        Err(AppError::from("Thread history exceeds pagination limit"))
    }

    async fn turns_page(&self, thread: &str, cursor: &Value) -> AppResult<Value> {
        let page = self
            .client
            .request(
                "thread/turns/list",
                json!({"threadId":thread,"sortDirection":"desc","itemsView":"full","limit":50,"cursor":cursor}),
            )
            .await?;
        if !page["data"].is_array() {
            return Err(AppError::from("Codex returned an invalid turn list"));
        }
        Ok(page)
    }
}

fn user_messages(turn: &Value) -> Vec<NativeMessage> {
    let id = turn["id"].as_str().unwrap_or_default();
    turn["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["type"] == "userMessage")
        .enumerate()
        .map(|(index, item)| NativeMessage {
            turn: id.into(),
            opens_turn: index == 0,
            content: digest(&item["content"]),
            carries_handoff: item["content"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|block| {
                    block["text"]
                        .as_str()
                        .is_some_and(handoff::is_handoff_context)
                }),
        })
        .collect()
}

/// 界面 blocks 与原生 content 的公共形式：换算规则与 `protocol::input` 一致，图片只认位置。
fn digest(content: &Value) -> Vec<String> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .map(|block| match block["type"].as_str() {
            Some("text") => block["text"].as_str().unwrap_or_default().to_string(),
            Some("image") => IMAGE.into(),
            Some("resource_link") => format!(
                "{}: {}",
                block["name"].as_str().unwrap_or("File"),
                block["uri"].as_str().unwrap_or_default()
            ),
            _ => block.to_string(),
        })
        // 交接上下文只发给 agent，界面气泡里没有。
        .filter(|part| !part.trim().is_empty() && !handoff::is_handoff_context(part))
        .collect()
}

fn match_turn(native: &[NativeMessage], request: &RewindRequest) -> Option<String> {
    let count = request.messages.len();
    let target = usize::from(request.has_previous);
    let start = native.len().checked_sub(count)?;
    if count <= target || (!request.has_previous && start != 0) {
        return None;
    }
    let tail = &native[start..];
    let same = tail.iter().zip(&request.messages).all(|(native, blocks)| {
        let shown = digest(&json!(blocks));
        !shown.is_empty() && shown == native.content
    });
    let message = &tail[target];
    let loses_context = tail[target..].iter().any(|entry| entry.carries_handoff);
    (same && !loses_context && message.opens_turn && !message.turn.is_empty())
        .then(|| message.turn.clone())
}

#[cfg(test)]
#[path = "rewind_tests.rs"]
mod tests;
