//! Incoming `session/request_permission`: auto-approval, cards and user answers.
use super::*;
use permissions::PermissionResolution;

impl AcpChatService {
    /// 某个权限请求此刻仍在等待时，返回它属于哪个会话实例、哪个 toolCall。
    /// 外部审批（IM 按钮）点按时据此核对，避免批准一个同 key 的新请求。
    pub async fn permission_binding(
        &self,
        chat_id: &str,
        request_key: &str,
    ) -> Option<PermissionBinding> {
        if let Some(session) = self.native_session(chat_id).await {
            return session.permission_binding(request_key).await;
        }
        let session = self.sessions.read().await.get(chat_id.trim()).cloned()?;
        let tool_call_id = session
            .pending_permissions
            .pending_tool_call(request_key)
            .await?;
        Some(PermissionBinding {
            instance_id: session.instance_id.clone(),
            tool_call_id,
        })
    }

    /// Relay the user's decision for a `session/request_permission` request.
    pub async fn respond_permission(
        &self,
        chat_id: &str,
        request_key: String,
        option_id: Option<String>,
    ) -> AppResult<()> {
        self.respond_permission_by(chat_id, request_key, option_id, "desktop")
            .await
    }

    /// 同 `respond_permission`，`by` 标明是哪一端处理的（进 `permission_resolved`）。
    pub async fn respond_permission_by(
        &self,
        chat_id: &str,
        request_key: String,
        option_id: Option<String>,
        by: &str,
    ) -> AppResult<()> {
        if let Some(session) = self.native_session(chat_id).await {
            return session.respond_permission(request_key, option_id, by).await;
        }
        let chosen = option_id.clone();
        let session = self.session(chat_id).await?;
        let outcome = match option_id {
            Some(option_id) => json!({"outcome": {"outcome": "selected", "optionId": option_id}}),
            None => json!({"outcome": {"outcome": "cancelled"}}),
        };
        let session_ref = &session;
        let recorded_key = request_key.clone();
        session
            .pending_permissions
            .respond(&request_key, |id, cancelling| async move {
                let outcome = if cancelling {
                    json!({"outcome": {"outcome": "cancelled"}})
                } else {
                    outcome
                };
                session_ref.respond(&id, Ok(outcome.clone())).await?;
                // 实时也发：在 IM 里批准时桌面卡片要消失，反之 IM 按钮要撤下。
                let option_id = if cancelling { None } else { chosen };
                session_ref.emit(
                    "permission_resolved",
                    json!({"requestKey":recorded_key,"optionId":option_id,"by":by,"result":outcome}),
                );
                Ok(())
            })
            .await
    }
}

/// 命中自动放行策略就代答，不弹卡，但 emit 通知留痕。
pub(super) async fn handle_permission_request(
    session: &Arc<AcpChatSession>,
    id: Value,
    params: Value,
) {
    let tool_kind = resolve_tool_kind(session, &params);
    let auto_outcome = auto_outcome(session, &params, tool_kind.as_deref());
    let request_key = permission_request_key(&id);
    let resolution = session
        .pending_permissions
        .register(
            request_key.clone(),
            id,
            auto_outcome,
            |id, outcome| async move { session.respond(&id, Ok(outcome)).await },
        )
        .await;
    match resolution {
        Ok(PermissionResolution::Pending) => {
            let tool_call_id = params["toolCall"]["toolCallId"]
                .as_str()
                .map(str::to_string);
            session
                .pending_permissions
                .bind_tool_call(&request_key, tool_call_id)
                .await;
            session.emit(
                "permission_request",
                json!({"requestKey": request_key, "params": params}),
            )
        }
        Ok(PermissionResolution::Approved) => session.emit(
            "notification",
            json!({
                "method": "ccpanes/auto-approved", "params": params, "resolvedKind": tool_kind,
            }),
        ),
        // Cancellation also covers requests already travelling on the
        // wire. They must neither create a new card nor auto-approve.
        Ok(PermissionResolution::Cancelled) => {}
        Err(error) => {
            debug!(chat_id = %session.chat_id, error = %error, "failed to answer ACP permission request")
        }
    }
}

/// kind 解析三级：请求自带 → tool_call 流里同 id 报过的 → 标题前缀推断（Kimi）。
fn resolve_tool_kind(session: &AcpChatSession, params: &Value) -> Option<String> {
    let tool_call = params.get("toolCall");
    let tool_call_id = tool_call
        .and_then(|call| call.get("toolCallId"))
        .and_then(Value::as_str);
    let cached_kind = tool_call_id.and_then(|call_id| {
        session
            .tool_kinds
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(call_id)
            .cloned()
    });
    tool_call
        .and_then(|call| call.get("kind"))
        .and_then(Value::as_str)
        .filter(|kind| !kind.is_empty())
        .map(str::to_string)
        .or(cached_kind)
        .or_else(|| {
            tool_call
                .and_then(|call| call.get("title"))
                .and_then(Value::as_str)
                .and_then(infer_tool_kind_from_title)
                .map(str::to_string)
        })
}

fn auto_outcome(
    session: &AcpChatSession,
    params: &Value,
    tool_kind: Option<&str>,
) -> Option<Value> {
    let (approved, wildcard) = {
        let kinds = session.effective_auto_approve();
        (
            auto_approves(&kinds, tool_kind),
            kinds.iter().any(|kind| kind == AUTO_APPROVE_ALL),
        )
    };
    let option_id = if approved {
        pick_auto_approve_option(
            params
                .get("options")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            wildcard,
        )
    } else {
        None
    };
    if approved && (option_id.is_some() || wildcard) {
        Some(match option_id {
            Some(option_id) => {
                json!({"outcome": {"outcome": "selected", "optionId": option_id}})
            }
            None => json!({"outcome": {"outcome": "cancelled"}}),
        })
    } else {
        None
    }
}

pub(super) fn permission_request_key(id: &Value) -> String {
    match id {
        Value::Number(number) => format!("n{number}"),
        Value::String(text) => format!("s{text}"),
        other => format!("v{other}"),
    }
}
