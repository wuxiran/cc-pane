//! 投递到本机 Bot：校验（共享 / hops / traceId）→ 受理并立即回执 → 后台跑一轮，
//! 期间按远程策略处理审批，结果写进 inbound 记录供轮询。

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tracing::{debug, info, warn};

use super::policy::{self, PolicyAction, PolicyCap, RemotePolicy};
use super::records::{
    MeshError, MeshFrom, MeshMessage, MeshMessageStatus, MeshRelay, PendingPermission,
};
use super::{trace, ActiveTrace, BotMeshService};
use crate::services::bot_service::{
    bot_chat_id, is_own_external_prompt, BotMessageOrigin, ExternalTurnOptions,
};
use crate::utils::{AppError, AppResult};

/// 同时在途的远程投递上限（超出 429 `MESH_BUSY`）。
const MAX_INFLIGHT: usize = 32;
const TEXT_MAX: usize = 100_000;

/// `POST /api/bots/{id}/messages` 的请求体。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboundRequest {
    pub text: String,
    #[serde(default)]
    pub prompt_id: Option<String>,
    /// 缺省 = 新对话（服务端生成）。
    #[serde(default)]
    pub trace_id: Option<String>,
    /// 缺省 = 0（人发起）。
    #[serde(default)]
    pub hops: Option<u32>,
    #[serde(default)]
    pub from: MeshFrom,
    /// 链路上游的原始来源与策略（只会让本回合更严，见 [`policy::resolve`]）。
    #[serde(default)]
    pub relay: Option<MeshRelay>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeliverAck {
    pub chat_id: String,
    pub prompt_id: String,
    pub trace_id: String,
    pub hops: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<RemotePolicy>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub duplicate: bool,
}

/// 来源是否算「远程」（远程策略生效）：设备令牌与 Cookie 网页会话。
pub fn is_remote_origin(origin: &str) -> bool {
    origin == "mobile" || origin.starts_with("device:")
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// inbound 记录的键：promptId 由发送方给，不同 Bot 之间可能撞，按 (botId, promptId) 记。
pub fn inbound_key(bot_id: &str, prompt_id: &str) -> String {
    format!("{bot_id}\u{1f}{prompt_id}")
}

/// 只认远程来源的上游信息（`desktop` / `bot:x` 之类出现在 relay 里没有意义）。
fn sanitize_relay(relay: Option<MeshRelay>) -> Option<MeshRelay> {
    relay.filter(|relay| is_remote_origin(&relay.origin) || relay.policy.is_some())
}

impl BotMeshService {
    /// 受理一条发给本机 Bot 的消息。`origin` 是权威来源（web 依设备令牌填写，
    /// 本机调用方填 `desktop` / `bot:<id>`）。
    pub async fn deliver(
        self: &Arc<Self>,
        bot_id: &str,
        request: InboundRequest,
        origin: String,
    ) -> AppResult<DeliverAck> {
        let text = request.text.trim().to_string();
        if text.is_empty() {
            return Err(AppError::coded(
                "ACP_PROMPT_REQUIRED",
                "text cannot be empty",
            ));
        }
        if text.chars().count() > TEXT_MAX {
            return Err(AppError::coded("MESH_BAD_REQUEST", "text is too long"));
        }
        let bot = self
            .bots
            .get(bot_id)
            .map_err(|_| AppError::coded("BOT_NOT_FOUND", format!("Bot not found: {bot_id}")))?;
        let relay = sanitize_relay(request.relay.clone());
        // 链路最严：本跳来源 + 上游原始来源 + 上游策略（本机接力也算远程回合）。
        let cap = policy::resolve(
            bot.remote_policy,
            &bot.remote_allow_kinds,
            &origin,
            relay.as_ref(),
        );
        if cap.is_some() && !bot.remote_shared {
            return Err(AppError::coded(
                "BOT_REMOTE_DENIED",
                "This bot does not accept messages from other devices",
            ));
        }
        if self.app.prepare_dsh.is_none()
            && crate::services::acp_engine::desktop_required(&bot.engine_id)
        {
            return Err(AppError::coded(
                "DESKTOP_REQUIRED",
                "This bot requires desktop authentication or launch preparation",
            ));
        }
        if let Some(cap) = cap.as_ref().filter(|c| c.policy != RemotePolicy::Full) {
            if let Some(reason) = policy::unenforceable_reason(&bot.engine_id) {
                return Err(AppError::coded(
                    "BOT_REMOTE_POLICY_UNENFORCEABLE",
                    format!(
                        "This bot's engine never asks for tool permission ({reason}), so the \
                         '{}' remote policy cannot be enforced; set it to full or use another engine",
                        cap.policy.as_str()
                    ),
                ));
            }
        }
        let prompt_id = request
            .prompt_id
            .filter(|id| !id.trim().is_empty() && id.len() <= 128)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let chat_id = bot_chat_id(&bot.id);
        let admission = self.admission.lock();
        // 网络重试幂等：同一 (Bot, promptId) 已受理过就回原回执。
        if let Some(existing) = self.inbound.get(&inbound_key(&bot.id, &prompt_id)) {
            return Ok(DeliverAck {
                chat_id,
                prompt_id,
                trace_id: existing.trace_id,
                hops: existing.hops,
                policy: existing.policy,
                duplicate: true,
            });
        }
        let hops = request.hops.unwrap_or(0);
        trace::check_hops(hops)?;
        let trace_id = match request.trace_id.filter(|t| !t.is_empty()) {
            Some(trace_id) if trace::valid_trace_id(&trace_id) => trace_id,
            Some(_) => return Err(AppError::coded("MESH_BAD_REQUEST", "traceId is invalid")),
            None => trace::new_trace_id(),
        };
        if self.inbound.count_where(|m| !m.status.is_terminal()) >= MAX_INFLIGHT {
            return Err(AppError::coded(
                "MESH_BUSY",
                "Too many bot messages in flight; retry later",
            ));
        }
        // Before the record and the ack: refused (retryable) once shutdown began.
        let work = self
            .hosted_work
            .get()
            .map(|work| work.admit())
            .transpose()?;
        self.guard.enter(&trace_id, &bot.id)?;
        let policy = cap.as_ref().map(|cap| cap.policy);
        let record = MeshMessage {
            prompt_id: prompt_id.clone(),
            trace_id: trace_id.clone(),
            hops,
            bot_id: bot.id.clone(),
            chat_id: chat_id.clone(),
            status: MeshMessageStatus::Queued,
            policy,
            origin: origin.clone(),
            from: request.from.clone(),
            reply: None,
            error: None,
            pending_permissions: Vec::new(),
            created_at: now_ms(),
            finished_at: None,
        };
        self.inbound
            .insert(inbound_key(&bot.id, &prompt_id), record);
        drop(admission);
        info!(bot = %bot.id, trace = %trace_id, hops, origin = %origin, policy = ?policy, "bot mesh: message accepted");
        let this = self.clone();
        // 接力给下游时带的「原始来源」：上游已有就沿用，否则本跳来源（若是远程）。
        let chain = cap.as_ref().map(|cap| MeshRelay {
            origin: relay
                .as_ref()
                .filter(|r| is_remote_origin(&r.origin))
                .map_or_else(|| origin.clone(), |r| r.origin.clone()),
            policy: Some(cap.policy),
            allow_kinds: cap.allow_kinds.clone(),
        });
        let job = InboundJob {
            work,
            admission: cap
                .as_ref()
                .map(|_| crate::services::bot_service::RemoteAdmission::capture(&bot)),
            bot_id: bot.id.clone(),
            cap,
            prompt_id: prompt_id.clone(),
            trace_id: trace_id.clone(),
            hops,
            text,
            origin,
            from: request.from,
            chain,
        };
        self.app
            .runtime
            .spawn(async move { this.run_inbound(job).await });
        Ok(DeliverAck {
            chat_id,
            prompt_id,
            trace_id,
            hops,
            policy,
            duplicate: false,
        })
    }

    pub fn inbound_message(&self, bot_id: &str, prompt_id: &str) -> AppResult<MeshMessage> {
        self.inbound
            .get(&inbound_key(bot_id, prompt_id))
            .ok_or_else(|| {
                AppError::coded(
                    "MESH_MESSAGE_NOT_FOUND",
                    "No such message (expired or never delivered here)",
                )
            })
    }

    async fn run_inbound(self: Arc<Self>, job: InboundJob) {
        let _work = job.work;
        let chat_id = bot_chat_id(&job.bot_id);
        let key = inbound_key(&job.bot_id, &job.prompt_id);
        // 先订阅再提交：审批事件一个不漏。接力用的 active trace 在回合真正被接纳时
        // （enforce 看到本条公告）才写入，排队期间不占位。
        let events = self.acp.subscribe_chat(&chat_id);
        let enforcer = self.app.runtime.spawn(self.clone().enforce(
            events,
            EnforceJob {
                chat_id: chat_id.clone(),
                key: key.clone(),
                bot_id: job.bot_id.clone(),
                cap: job.cap.clone(),
                trace: ActiveTrace {
                    prompt_id: job.prompt_id.clone(),
                    trace_id: job.trace_id.clone(),
                    hops: job.hops,
                    relay: job.chain.clone(),
                },
            },
        ));
        let options = ExternalTurnOptions {
            admission: job.admission,
            prompt_origin: Some(job.origin.clone()),
            auto_approve_override: job
                .cap
                .as_ref()
                .map(|cap| policy::remote_auto_approve_kinds(cap.policy, &cap.allow_kinds)),
            announce_extra: Some(json!({
                "from": job.from,
                "sender": job.origin,
                "traceId": job.trace_id,
                "hops": job.hops,
            })),
        };
        let result = self
            .bots
            .submit_external_with(
                &self.app,
                &job.bot_id,
                &job.prompt_id,
                &job.text,
                BotMessageOrigin::Remote,
                options,
            )
            .await;
        // 先停掉 enforcer 并等它真正退出，再按 promptId 清——否则落后的 enforcer
        // 可能在清除之后又把本条写回去。
        enforcer.abort();
        let _ = enforcer.await;
        self.clear_active_trace(&job.bot_id, &job.prompt_id);
        self.inbound.update(&key, |record| {
            record.finished_at = Some(now_ms());
            record.pending_permissions.clear();
            match &result {
                Ok(reply) => {
                    record.status = MeshMessageStatus::Done;
                    record.reply = Some(reply.clone());
                }
                Err(error) => {
                    record.status = MeshMessageStatus::Failed;
                    record.error = Some(MeshError {
                        code: error.code().unwrap_or("MESH_ERROR").to_string(),
                        message: error.message().to_string(),
                    });
                }
            }
        });
        if let Err(error) = &result {
            warn!(bot = %job.bot_id, error = %error, "bot mesh: delivery failed");
        }
    }

    /// 本回合的审批：deny 自动拒、full 兜底放行，其余登记为待处理（发起方 /
    /// 本机主人任一方处理后由 `permission_resolved` 收掉）。
    async fn enforce(
        self: Arc<Self>,
        mut events: crate::services::ChatEventStream,
        job: EnforceJob,
    ) {
        let EnforceJob {
            chat_id,
            key: prompt_id,
            bot_id,
            cap,
            trace,
        } = job;
        let policy = cap.as_ref().map(|cap| cap.policy);
        let allow_kinds = cap.map(|cap| cap.allow_kinds).unwrap_or_default();
        let own_prompt = trace.prompt_id.clone();
        let mut started = false;
        while let Some(event) = events.recv().await {
            if !started {
                if is_own_external_prompt(&event, &chat_id, &own_prompt) {
                    started = true;
                    // 回合真正被接纳：此刻这个 Bot 只在跑这一条。
                    self.set_active_trace(&bot_id, trace.clone());
                    self.inbound
                        .update(&prompt_id, |r| r.status = MeshMessageStatus::Running);
                }
                continue;
            }
            match event.kind.as_str() {
                "turn_ended" => {
                    self.clear_active_trace(&bot_id, &own_prompt);
                    break;
                }
                "permission_request" => {
                    let Some(key) = event.payload["requestKey"].as_str().map(str::to_string) else {
                        continue;
                    };
                    let params = event.payload["params"].clone();
                    let action = match policy {
                        Some(policy) => policy::decide(policy, &allow_kinds, &params),
                        None => PolicyAction::Ask,
                    };
                    let by = format!("policy:{}", policy.map_or("local", RemotePolicy::as_str));
                    let answered = match &action {
                        PolicyAction::Approve(option) => {
                            self.answer(&chat_id, &key, Some(option.clone()), &by).await
                        }
                        PolicyAction::Reject(option) => {
                            self.answer(&chat_id, &key, option.clone(), &by).await
                        }
                        PolicyAction::Ask => false,
                    };
                    if !answered {
                        self.inbound.update(&prompt_id, |r| {
                            r.pending_permissions.push(PendingPermission {
                                request_key: key.clone(),
                                params,
                            });
                            r.status = MeshMessageStatus::WaitingPermission;
                        });
                    }
                }
                "elicitation_request" if policy == Some(RemotePolicy::Deny) => {
                    if let Some(key) = event.payload["requestKey"].as_str() {
                        let _ = self
                            .acp
                            .respond_elicitation_by(
                                &chat_id,
                                key.to_string(),
                                json!({"action": "decline"}),
                                "policy:deny",
                            )
                            .await;
                    }
                }
                "permission_resolved" => {
                    let key = event.payload["requestKey"].as_str().unwrap_or_default();
                    self.inbound.update(&prompt_id, |r| {
                        r.pending_permissions.retain(|p| p.request_key != key);
                        if r.pending_permissions.is_empty()
                            && r.status == MeshMessageStatus::WaitingPermission
                        {
                            r.status = MeshMessageStatus::Running;
                        }
                    });
                }
                _ => {}
            }
        }
    }

    async fn answer(&self, chat_id: &str, key: &str, option: Option<String>, by: &str) -> bool {
        match self
            .acp
            .respond_permission_by(chat_id, key.to_string(), option, by)
            .await
        {
            Ok(()) => true,
            Err(error) => {
                debug!(chat = %chat_id, error = %error, "bot mesh: policy answer failed");
                false
            }
        }
    }
}

struct InboundJob {
    /// Held until `run_inbound` returns.
    work: Option<crate::services::hosted_work::WorkTicket>,
    admission: Option<crate::services::bot_service::RemoteAdmission>,
    bot_id: String,
    /// 生效的远程策略（None = 纯本机回合）。
    cap: Option<PolicyCap>,
    prompt_id: String,
    trace_id: String,
    hops: u32,
    text: String,
    origin: String,
    from: MeshFrom,
    /// 本回合再转出去时带给下游的链路信息。
    chain: Option<MeshRelay>,
}

struct EnforceJob {
    chat_id: String,
    /// inbound 记录键。
    key: String,
    bot_id: String,
    cap: Option<PolicyCap>,
    trace: ActiveTrace,
}

/// 便于路由层构造（测试也用）。
pub fn parse_inbound(body: Value) -> AppResult<InboundRequest> {
    serde_json::from_value(body)
        .map_err(|error| AppError::coded("MESH_BAD_REQUEST", format!("Invalid body: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_origins() {
        assert!(is_remote_origin("device:mac"));
        assert!(is_remote_origin("mobile"));
        assert!(!is_remote_origin("desktop"));
        assert!(!is_remote_origin("bot:x"));
    }

    #[test]
    fn phone_body_without_trace_or_hops_parses() {
        let parsed =
            parse_inbound(json!({"text": "hi", "promptId": "p1", "from": {"device": "iPhone"}}))
                .unwrap();
        assert_eq!(parsed.prompt_id.as_deref(), Some("p1"));
        assert!(parsed.trace_id.is_none());
        assert!(parsed.hops.is_none());
        assert!(parsed.relay.is_none());
        assert_eq!(parsed.from.device.as_deref(), Some("iPhone"));
        assert!(parse_inbound(json!({"from": {}})).is_err());
    }

    #[test]
    fn relay_parses_and_local_origins_are_dropped() {
        let parsed = parse_inbound(json!({
            "text": "hi",
            "relay": {"origin": "mobile", "policy": "ask_origin"}
        }))
        .unwrap();
        let relay = parsed.relay.unwrap();
        assert_eq!(relay.origin, "mobile");
        assert_eq!(relay.policy, Some(RemotePolicy::AskOrigin));
        assert!(sanitize_relay(Some(MeshRelay {
            origin: "desktop".into(),
            ..Default::default()
        }))
        .is_none());
    }

    #[test]
    fn inbound_keys_are_scoped_by_bot() {
        assert_ne!(inbound_key("a", "p"), inbound_key("b", "p"));
        assert_eq!(inbound_key("a", "p"), inbound_key("a", "p"));
    }

    #[test]
    fn ack_omits_duplicate_when_false() {
        let ack = DeliverAck {
            chat_id: "bot-a".into(),
            prompt_id: "p".into(),
            trace_id: "t".into(),
            hops: 0,
            policy: Some(RemotePolicy::AskOrigin),
            duplicate: false,
        };
        let value = serde_json::to_value(ack).unwrap();
        assert!(value.get("duplicate").is_none());
        assert_eq!(value["policy"], "ask_origin");
        assert_eq!(value["chatId"], "bot-a");
    }
}
