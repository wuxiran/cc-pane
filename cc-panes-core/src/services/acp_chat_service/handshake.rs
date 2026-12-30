//! `initialize` plus opening the ACP session: fork, load, resume or new.
use super::*;

/// What every session-opening request of one handshake needs.
struct Handshake<'a> {
    session: &'a Arc<AcpChatSession>,
    initialize: &'a Value,
    capabilities: Option<&'a Value>,
    cwd: &'a str,
    mcp_servers: &'a [Value],
}

/// Outcome of trying to continue an earlier conversation.
#[derive(Default)]
struct Continuation {
    resumed_session_id: Option<String>,
    session_response: Option<Value>,
    /// 降级成新会话时记下原会话 id：本地转写据此以只读前缀恢复（§8）。
    fallback_from: Option<String>,
    /// loadSession 成功：协议回放只有本会话正文，继承段（更早会话/换引擎交接）另推。
    loaded: bool,
    /// session/resume 成功：上下文接回，但协议侧没有回放，旧正文靠本地转写。
    resumed_without_replay: bool,
}

impl AcpChatService {
    pub(super) async fn handshake(
        &self,
        session: &Arc<AcpChatSession>,
        spec: &AcpLaunchSpec,
    ) -> AppResult<AcpChatSnapshot> {
        let cwd = spec.cwd.as_str();
        let initialize = request_initialize(session).await?;

        session
            .steering
            .store(steer::advertised(&initialize), Ordering::Release);
        let capabilities = initialize.get("agentCapabilities").cloned();
        {
            let mut snapshot = session.snapshot.write().await;
            snapshot.agent_capabilities = capabilities.clone();
            snapshot.goal_actions = goal::advertised(&initialize);
            snapshot.protocol_version = initialize.get("protocolVersion").and_then(Value::as_u64);
        }

        let mcp_servers = self.negotiate_mcp_servers(spec, capabilities.as_ref());
        let handshake = Handshake {
            session,
            initialize: &initialize,
            capabilities: capabilities.as_ref(),
            cwd,
            mcp_servers: &mcp_servers,
        };
        let mut continuation = handshake.continue_conversation(spec).await?;

        let (acp_session_id, response) = if let (Some(id), Some(response)) = (
            continuation.resumed_session_id.take(),
            continuation.session_response.take(),
        ) {
            (id, response)
        } else {
            handshake.new_session().await?
        };

        if let Some(grant) = &session.prepared {
            prepared::check_initial_mode(&response)?;
            grant.check().await?;
        }
        self.publish_ready(session, &acp_session_id, &response)
            .await?;
        self.write_chat_meta(&acp_session_id, &spec.engine_id, cwd, None);
        self.restore_transcript(session, &acp_session_id, &continuation);
        session.emit_state().await;
        Ok(session.snapshot().await)
    }

    /// http 形态的 MCP 服务器要求 agent 广告 mcpCapabilities.http；不广告的
    /// 引擎不再静默丢弃——降级成 stdio 形态（cc-panes-ctl mcp-proxy，stdio 是
    /// ACP 基线能力），ctl 解析不到才退回旧的丢弃行为。
    fn negotiate_mcp_servers(
        &self,
        spec: &AcpLaunchSpec,
        capabilities: Option<&Value>,
    ) -> Vec<Value> {
        let ctl_path = self.ctl_env_path();
        spec.mcp_servers
            .iter()
            .filter_map(|server| match server.get("type").and_then(Value::as_str) {
                Some("http") => {
                    if capability(capabilities, &["mcpCapabilities", "http"]) {
                        Some(server.clone())
                    } else {
                        http_to_stdio_fallback(server, ctl_path.as_deref())
                    }
                }
                Some("sse") => {
                    capability(capabilities, &["mcpCapabilities", "sse"]).then(|| server.clone())
                }
                // stdio 是基线能力
                _ => Some(server.clone()),
            })
            .collect()
    }

    /// Claim the conversation and flip to Ready under one snapshot write lock.
    async fn publish_ready(
        &self,
        session: &AcpChatSession,
        acp_session_id: &str,
        response: &Value,
    ) -> AppResult<()> {
        let mut snapshot = session.snapshot.write().await;
        session
            .owner
            .lock()
            .as_mut()
            .ok_or_else(|| AppError::from("Chat ended during handshake"))?
            .bind(&self.chats_dir, acp_session_id)?;
        snapshot.acp_session_id = Some(acp_session_id.to_string());
        snapshot.modes = response.get("modes").filter(|v| !v.is_null()).cloned();
        snapshot.models = response.get("models").filter(|v| !v.is_null()).cloned();
        snapshot.config_options = response
            .get("configOptions")
            .filter(|v| v.is_array())
            .cloned()
            .map(normalize_config_options);
        snapshot.phase = AcpChatPhase::Ready;
        Ok(())
    }

    fn restore_transcript(
        &self,
        session: &AcpChatSession,
        acp_session_id: &str,
        continuation: &Continuation,
    ) {
        if let Some(from) = continuation.fallback_from.as_deref() {
            // 先于 ready 状态推送：前端据此把旧转写放进只读前缀而非新会话正文。
            // 不进运行日志（emit_live）——这是本地回显，不是 agent 产出。
            if let Some(payload) = transcript::inherit(&self.chats_dir, from, acp_session_id) {
                session.emit_live("transcript_restore", payload);
            }
        } else if continuation.loaded {
            if let Some(payload) = transcript::inherited_restore(&self.chats_dir, acp_session_id) {
                session.emit_live("transcript_restore", payload);
            }
        } else if continuation.resumed_without_replay {
            if let Some(payload) = transcript::resume_restore(&self.chats_dir, acp_session_id) {
                session.emit_live("transcript_restore", payload);
            }
        }
    }
}

impl Handshake<'_> {
    /// 优先续接：agent 广告 loadSession 且调用方带了会话 id。失败则降级
    /// 新会话（旧会话可能已被 agent 侧清理），降级必须对用户可见。
    async fn continue_conversation(&self, spec: &AcpLaunchSpec) -> AppResult<Continuation> {
        let mut continuation = Continuation::default();
        if let Some(source) = spec.fork_acp_session_id.as_deref() {
            let (child, response) = fork::fork_session(
                self.session,
                source,
                self.capabilities,
                self.cwd,
                self.mcp_servers,
            )
            .await?;
            continuation.resumed_session_id = Some(child);
            continuation.session_response = Some(response);
        } else if let Some(resume_id) = spec
            .resume_acp_session_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            if capability(self.capabilities, &["loadSession"]) {
                self.load_session(resume_id, &mut continuation).await?;
            } else if supports_session_resume(self.capabilities) {
                self.resume_session(resume_id, &mut continuation).await?;
            } else {
                continuation.fallback_from = Some(resume_id.to_string());
                self.session.emit(
                    "notification",
                    json!({
                        "method": "ccpanes/load-unsupported",
                        "params": {"engineId": spec.engine_id},
                    }),
                );
            }
        }
        Ok(continuation)
    }

    async fn load_session(
        &self,
        resume_id: &str,
        continuation: &mut Continuation,
    ) -> AppResult<()> {
        let session = self.session;
        match self.request_load(resume_id).await {
            Ok(response) => {
                continuation.resumed_session_id = Some(resume_id.to_string());
                continuation.session_response = Some(response);
                continuation.loaded = true;
            }
            Err(error)
                if error.code() == Some("ACP_HANDSHAKE_TIMEOUT") || is_auth_required(&error) =>
            {
                return Err(error);
            }
            Err(error) => {
                warn!(chat_id = %session.chat_id, error = %error, "ACP session/load failed; starting a fresh session");
                self.fall_back(resume_id, &error, continuation);
            }
        }
        Ok(())
    }

    async fn request_load(&self, resume_id: &str) -> AppResult<Value> {
        let Self {
            session,
            cwd,
            mcp_servers,
            ..
        } = self;
        auth::retry(session, self.initialize, || {
            replay::load(
                |phase| {
                    session.emit(
                        "history_replay",
                        json!({
                            "phase": phase, "acpSessionId": resume_id,
                        }),
                    )
                },
                async {
                    tokio::time::timeout(
                        HANDSHAKE_TIMEOUT,
                        session.request(
                            "session/load",
                            json!({
                                "sessionId": resume_id,
                                "cwd": cwd,
                                "mcpServers": mcp_servers,
                            }),
                        ),
                    )
                    .await
                    .map_err(|_| {
                        AppError::coded("ACP_HANDSHAKE_TIMEOUT", "ACP session/load timed out")
                    })?
                },
            )
        })
        .await
    }

    /// 不广告 loadSession、但广告 `sessionCapabilities.resume`（如 DeepSeek
    /// Harness）：`session/resume` 让 agent 接回原会话上下文，只是不回放历史。
    /// 画面上的旧消息由本地转写补（同 id，见 transcript::resume_restore）。
    async fn resume_session(
        &self,
        resume_id: &str,
        continuation: &mut Continuation,
    ) -> AppResult<()> {
        let Self {
            session,
            cwd,
            mcp_servers,
            ..
        } = self;
        let resume = auth::retry(session, self.initialize, || async {
            tokio::time::timeout(
                HANDSHAKE_TIMEOUT,
                session.request(
                    "session/resume",
                    json!({
                        "sessionId": resume_id,
                        "cwd": cwd,
                        "mcpServers": mcp_servers,
                    }),
                ),
            )
            .await
            .map_err(|_| AppError::coded("ACP_HANDSHAKE_TIMEOUT", "ACP session/resume timed out"))?
        })
        .await;
        match resume {
            Ok(response) => {
                continuation.resumed_session_id = Some(resume_id.to_string());
                continuation.session_response = Some(response);
                continuation.resumed_without_replay = true;
            }
            Err(error)
                if error.code() == Some("ACP_HANDSHAKE_TIMEOUT") || is_auth_required(&error) =>
            {
                return Err(error);
            }
            Err(error) => {
                warn!(chat_id = %session.chat_id, error = %error, "ACP session/resume failed; starting a fresh session");
                self.fall_back(resume_id, &error, continuation);
            }
        }
        Ok(())
    }

    fn fall_back(&self, resume_id: &str, error: &AppError, continuation: &mut Continuation) {
        continuation.fallback_from = Some(resume_id.to_string());
        self.session.emit(
            "notification",
            json!({
                "method": "ccpanes/load-failed",
                "params": {"error": error.to_string()},
            }),
        );
    }

    async fn new_session(&self) -> AppResult<(String, Value)> {
        let Self {
            session,
            cwd,
            mcp_servers,
            ..
        } = self;
        let new_session_params = json!({"cwd": cwd, "mcpServers": mcp_servers});
        let new_session = auth::retry(session, self.initialize, || async {
            tokio::time::timeout(
                HANDSHAKE_TIMEOUT,
                session.request("session/new", new_session_params.clone()),
            )
            .await
            .map_err(|_| AppError::coded("ACP_HANDSHAKE_TIMEOUT", "ACP session/new timed out"))?
        })
        .await?;
        let id = new_session
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string)
            .ok_or_else(|| {
                AppError::coded(
                    "ACP_HANDSHAKE_FAILED",
                    "ACP session/new returned no sessionId",
                )
            })?;
        Ok((id, new_session))
    }
}

async fn request_initialize(session: &AcpChatSession) -> AppResult<Value> {
    tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        session.request(
            "initialize",
            json!({
                "protocolVersion": ACP_PROTOCOL_VERSION,
                // 客户端能力（acp_client_ops.rs 兑现）：agent 经我们读写文件、跑
                // 命令，工具卡才能拿到实时终端输出与 diff 前后文。
                // 远端会话不声明：这些请求会落到本机文件系统上，路径却是对方机器的。
                "clientCapabilities": {
                    "fs": {"readTextFile": !session.remote, "writeTextFile": !session.remote},
                    "terminal": !session.remote,
                    "elicitation": {"form": {}},
                    // claude-agent-acp 的扩展能力：转发子 agent 的正文/思维链（条目
                    // 带 `_meta.claudeCode.parentToolUseId`），不声明则适配器一律剥掉，
                    // 前端只能看到 Task 卡和它的最终汇报。
                    "_meta": {"subagent-transcript": true},
                },
            }),
        ),
    )
    .await
    .map_err(|_| AppError::coded("ACP_HANDSHAKE_TIMEOUT", "ACP initialize timed out"))?
}

fn capability(capabilities: Option<&Value>, path: &[&str]) -> bool {
    let mut node = capabilities;
    for key in path {
        node = node.and_then(|value| value.get(key));
    }
    node.and_then(Value::as_bool).unwrap_or(false)
}

/// Agent 是否广告 ACP `sessionCapabilities.resume`（能力是对象 `{}`，不是布尔）。
pub(super) fn supports_session_resume(capabilities: Option<&Value>) -> bool {
    capabilities
        .and_then(|value| value.pointer("/sessionCapabilities/resume"))
        .is_some_and(|value| !value.is_null() && value != &Value::Bool(false))
}

/// http 形态 MCP 服务器 → stdio 形态（cc-panes-ctl mcp-proxy 子命令，stdio 是
/// ACP 基线能力，所有引擎都收）。ctl 解析不到返回 None——调用方退回丢弃。
pub(super) fn http_to_stdio_fallback(server: &Value, ctl_path: Option<&str>) -> Option<Value> {
    let ctl = ctl_path?;
    let name = server
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("ccpanes");
    Some(json!({
        "name": name,
        "command": ctl,
        "args": ["mcp-proxy"],
        "env": [],
    }))
}
