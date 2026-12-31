//! 插话：把一条消息送进正在跑的回合，不另开回合。
//!
//! 三种引擎：
//! - 原生 Codex：App Server 的 `turn/steer`（`native/runtime.rs`）；
//! - 声明了 `_meta.steering.supported` 的 ACP agent（claude-agent-acp）：扩展请求
//!   `_session/steering`。Claude 会中断正在执行的那条命令，带着新消息继续同一回合；
//! - 其余 ACP agent 没有插话方法，由界面改走「取消当前回合再发」。
use super::*;

const STEER_METHOD: &str = "_session/steering";
const STEER_TIMEOUT: Duration = Duration::from_secs(30);

/// 插话的结果。`Deferred` / `Unsupported` 都保证消息**没有**交给 agent，调用方可以放心重发；
/// 说不准是否送达的情况（超时、断线）一律走 `Err`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SteerOutcome {
    /// 当前回合已收下。
    Accepted,
    /// 这个回合收不了（刚结束、agent 拒绝、消息是命令或要加载技能）：留到下一轮发。
    Deferred,
    /// 引擎没有插话能力。
    Unsupported,
}

pub(super) fn advertised(initialize: &Value) -> bool {
    initialize
        .pointer("/_meta/steering/supported")
        .and_then(Value::as_bool)
        == Some(true)
}

fn texts(blocks: &[Value]) -> impl Iterator<Item = &str> {
    blocks.iter().filter_map(|block| block["text"].as_str())
}

/// 正文里 `$` 后面的名字，可能是技能，也可能只是 `$emit`、`$PATH`：要对照技能列表才算数。
pub(super) fn dollar_names(blocks: &[Value]) -> Vec<&str> {
    texts(blocks)
        .flat_map(|text| text.split('$').skip(1))
        .map(|rest| {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':')))
                .unwrap_or(rest.len());
            rest[..end].trim_end_matches([':', '-'])
        })
        .filter(|name| name.starts_with(|c: char| c.is_ascii_alphabetic()))
        .collect()
}

/// 整条消息是不是斜杠命令（`/compact`）。命令只在新回合开头生效；`/Users/a` 这种路径不算。
pub(super) fn is_command(blocks: &[Value]) -> bool {
    texts(blocks)
        .next()
        .and_then(|text| text.split_whitespace().next())
        .and_then(|word| word.strip_prefix('/'))
        .is_some_and(|name| {
            name.starts_with(|c: char| c.is_ascii_alphabetic()) && !name.contains('/')
        })
}

impl AcpChatService {
    pub async fn steer(
        self: &Arc<Self>,
        chat_id: &str,
        blocks: Vec<Value>,
        user: UserPrompt,
    ) -> AppResult<SteerOutcome> {
        let _work = self.admit_work()?;
        if blocks.is_empty() {
            return Err(AppError::coded(
                "ACP_PROMPT_REQUIRED",
                "ACP prompt cannot be empty",
            ));
        }
        if let Some(session) = self.native_session(chat_id).await {
            return session.steer(blocks, user).await;
        }
        self.session(chat_id).await?.steer(blocks, user).await
    }
}

impl AcpChatSession {
    async fn steer(&self, blocks: Vec<Value>, user: UserPrompt) -> AppResult<SteerOutcome> {
        // 和取消、回合收尾互斥，保证写出去时回合还在跑。
        let turn = self.turn_control.lock().await;
        let acp_session_id = {
            let snapshot = self.snapshot.read().await;
            // 停止之后到回合真正结束之间，agent 会收下消息却不再执行。
            if snapshot.phase != AcpChatPhase::Generating
                || self.turn_cancelled.load(Ordering::Acquire)
            {
                return Ok(SteerOutcome::Deferred);
            }
            snapshot.acp_session_id.clone()
        };
        if !self.steering.load(Ordering::Acquire) {
            return Ok(SteerOutcome::Unsupported);
        }
        let Some(acp_session_id) = acp_session_id.filter(|_| !is_command(&blocks)) else {
            return Ok(SteerOutcome::Deferred);
        };
        if let Some(grant) = &self.prepared {
            grant.check().await?;
        }
        let response = self
            .send_request(
                STEER_METHOD,
                json!({
                    "sessionId": acp_session_id,
                    "prompt": blocks,
                    // 回合刚好结束时不要自作主张另开一轮：那一轮不受我们管。
                    "_meta": {"steering": {"idleBehavior": "promptRequired"}},
                }),
            )
            .await?;
        drop(turn);
        let reply = tokio::time::timeout(
            STEER_TIMEOUT,
            Self::receive_response(STEER_METHOD, response),
        )
        .await
        .map_err(|_| {
            AppError::coded("ACP_STEER_TIMEOUT", "The agent did not confirm the message")
        })?;
        match reply {
            Ok(result) if result["outcome"] == "promptRequired" => Ok(SteerOutcome::Deferred),
            Ok(_) => {
                self.record_event(event_log::USER_PROMPT_KIND, &json!({"prompt": blocks}));
                self.emit_live(
                    event_log::USER_PROMPT_KIND,
                    json!({"promptId": user.prompt_id, "blocks": blocks, "origin": user.origin}),
                );
                Ok(SteerOutcome::Accepted)
            }
            // agent 明确拒绝 = 没收下。
            Err(error) if error.code() == Some("ACP_AGENT_ERROR") => {
                tracing::info!(%error, "ACP agent declined to steer the active turn");
                Ok(SteerOutcome::Deferred)
            }
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
#[path = "steer_tests.rs"]
mod tests;
