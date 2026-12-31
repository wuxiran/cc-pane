//! `/goal`：agent 跨回合一直干到目标达成。
//!
//! - 原生 Codex：`thread/goal/*`。目标激活期间 Codex 自己开回合，见 `native/goal.rs`；
//! - 声明了 `_meta.goal` 的 ACP agent（claude-agent-acp）：目标循环跑在同一个
//!   `session/prompt` 里，设定就是一轮普通回合，回合中清除走扩展请求 `_session/goal`；
//! - 其余引擎不支持，由界面说明，不会把 `/goal` 当普通消息发出去。
use super::*;

const GOAL_METHOD: &str = "_session/goal";
const GOAL_TIMEOUT: Duration = Duration::from_secs(30);

/// 快照里的当前目标。`status`：Codex 原样（active / paused / blocked / usageLimited /
/// budgetLimited / complete）；ACP 只有 active，agent 自己收掉目标时记为 `ended`
/// （协议不区分「达成」和「放弃」，不替它下结论）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatGoal {
    pub objective: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_used: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_used_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iterations: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reason: Option<String>,
}

impl ChatGoal {
    pub(super) fn parse(value: &Value) -> Option<Self> {
        serde_json::from_value::<Self>(value.clone())
            .ok()
            .filter(|goal| !goal.objective.trim().is_empty())
    }
    pub(super) fn is_active(&self) -> bool {
        self.status == "active"
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum GoalAction {
    Set { objective: String },
    Clear,
    Pause,
    Resume,
}

impl GoalAction {
    fn name(&self) -> &'static str {
        match self {
            Self::Set { .. } => "set",
            Self::Clear => "clear",
            Self::Pause => "pause",
            Self::Resume => "resume",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GoalOutcome {
    /// 已生效，没有因此开新回合。
    Applied,
    /// 已生效，并且开始了一个回合。
    Started,
    /// 引擎不支持这个动作，什么都没发出去。
    Unsupported,
}

/// 会话列表里的状态。能暂停的引擎（原生 Codex）目标激活时马上会自己开下一轮，
/// 两轮之间的空档不算空闲，否则手机轮询撞上就误报「做完了」。
/// 其他引擎停下后目标仍是 active，但要等用户发消息，照实显示空闲。
pub(super) fn shown_phase(snapshot: &AcpChatSnapshot) -> AcpChatPhase {
    let continues = snapshot.goal.as_ref().is_some_and(ChatGoal::is_active)
        && snapshot.goal_actions.iter().any(|action| action == "pause");
    if continues && snapshot.phase == AcpChatPhase::Ready {
        AcpChatPhase::Generating
    } else {
        snapshot.phase
    }
}

pub(super) fn advertised(initialize: &Value) -> Vec<String> {
    let goal = &initialize["_meta"]["goal"];
    if goal["controlMethod"] != GOAL_METHOD {
        return Vec::new();
    }
    goal["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|action| matches!(*action, "set" | "clear"))
        .map(str::to_owned)
        .collect()
}

/// `session_info_update` 的 `_meta.goal` 同步进快照。
pub(super) async fn sync_into_snapshot(session: &AcpChatSession, params: &Value) {
    let update = &params["update"];
    if update["sessionUpdate"] != "session_info_update" {
        return;
    }
    let Some(value) = update.pointer("/_meta/goal") else {
        return;
    };
    {
        let mut snapshot = session.snapshot.write().await;
        let next = if value.is_null() {
            snapshot.goal.clone().map(|goal| ChatGoal {
                status: "ended".into(),
                ..goal
            })
        } else {
            ChatGoal::parse(value)
        };
        if next == snapshot.goal {
            return;
        }
        snapshot.goal = next;
    }
    session.emit_state().await;
}

impl AcpChatService {
    pub async fn goal(
        self: &Arc<Self>,
        chat_id: &str,
        action: GoalAction,
        user: UserPrompt,
    ) -> AppResult<GoalOutcome> {
        let work = self.admit_work()?;
        let action = match action {
            GoalAction::Set { objective } if objective.trim().is_empty() => {
                return Err(AppError::coded("ACP_GOAL_REQUIRED", "A goal is required"))
            }
            GoalAction::Set { objective } => GoalAction::Set {
                objective: objective.trim().into(),
            },
            other => other,
        };
        let native = self.native_session(chat_id).await;
        let snapshot = match &native {
            Some(session) => session.snapshot().await,
            None => self.session(chat_id).await?.snapshot().await,
        };
        if !snapshot
            .goal_actions
            .iter()
            .any(|name| name == action.name())
        {
            return Ok(GoalOutcome::Unsupported);
        }
        if let Some(session) = native {
            if let (Some(id), GoalAction::Set { objective }) = (&snapshot.acp_session_id, &action) {
                self.note_chat_title(id, objective);
            }
            return session.goal(action).await;
        }
        let command = match action {
            GoalAction::Set { objective } => format!("/goal {objective}"),
            _ => {
                let session = self.session(chat_id).await?;
                if session.clear_goal_in_turn().await? {
                    return Ok(GoalOutcome::Applied);
                }
                return self
                    .clear_goal_when_idle(work, chat_id, &session, user)
                    .await;
            }
        };
        self.goal_turn(work, chat_id, command, user).await?;
        Ok(GoalOutcome::Started)
    }

    /// 先收掉目标，agent 随后报来的 null 就不会记成「已结束」；这一轮没发出去则放回。
    async fn clear_goal_when_idle(
        self: &Arc<Self>,
        work: impl Send + 'static,
        chat_id: &str,
        session: &AcpChatSession,
        user: UserPrompt,
    ) -> AppResult<GoalOutcome> {
        let previous = session.snapshot.write().await.goal.take();
        if let Err(error) = self
            .goal_turn(work, chat_id, "/goal clear".into(), user)
            .await
        {
            let mut snapshot = session.snapshot.write().await;
            if snapshot.goal.is_none() {
                snapshot.goal = previous;
            }
            drop(snapshot);
            session.emit_state().await;
            return Err(error);
        }
        Ok(GoalOutcome::Started)
    }

    /// `/goal …` 必须是整条消息的开头，所以不并入隐藏前言（留给下一条普通消息）。
    async fn goal_turn(
        self: &Arc<Self>,
        work: impl Send + 'static,
        chat_id: &str,
        command: String,
        user: UserPrompt,
    ) -> AppResult<()> {
        let session = self.session(chat_id).await?;
        let admission = Admission::new(Arc::new(Preambles::default()), chat_id, None, Some(user));
        let service = self.clone();
        let blocks = vec![json!({"type":"text","text":command})];
        let (ack, accepted) = oneshot::channel();
        tokio::spawn(async move {
            let _work = work;
            match service.prepare_turn(session, blocks, admission).await {
                Ok((session, response)) => {
                    let _ = ack.send(Ok(()));
                    let _ = prompt::run_turn(&session, response).await;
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
}

impl AcpChatSession {
    /// 回合进行中清除目标；空闲时返回 false，由调用方另开一轮。
    async fn clear_goal_in_turn(&self) -> AppResult<bool> {
        let turn = self.turn_control.lock().await;
        let (id, previous) = {
            let mut snapshot = self.snapshot.write().await;
            if snapshot.phase != AcpChatPhase::Generating {
                return Ok(false);
            }
            // 用户主动清除：先收掉，随后 agent 报来的 null 不再记成「已结束」。
            let previous = snapshot.goal.take();
            (snapshot.acp_session_id.clone(), previous)
        };
        let result = async {
            if let Some(grant) = &self.prepared {
                grant.check().await?;
            }
            let response = self
                .send_request(GOAL_METHOD, json!({"sessionId":id,"action":"clear"}))
                .await?;
            drop(turn);
            tokio::time::timeout(GOAL_TIMEOUT, Self::receive_response(GOAL_METHOD, response))
                .await
                .map_err(|_| {
                    AppError::coded("ACP_GOAL_TIMEOUT", "The agent did not confirm the change")
                })?
        }
        .await;
        if result.is_err() {
            let mut snapshot = self.snapshot.write().await;
            if snapshot.goal.is_none() {
                snapshot.goal = previous;
            }
        }
        self.emit_state().await;
        result.map(|_| true)
    }
}

#[cfg(test)]
#[path = "goal_tests.rs"]
mod tests;
