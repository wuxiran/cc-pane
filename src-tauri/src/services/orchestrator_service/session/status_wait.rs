//! 会话状态查询与 wait_for_session：调用方会话解析、状态查询（含待批准探测）与 JSON 投影、
//! wait 观测与等待循环、自动提交用的状态读取。
//!
//! wait 观测与等待循环本体在 `cc_panes_core::orchestration::wait`（docs/121 3.2）。
use super::*;

pub(super) use cc_panes_core::orchestration::wait::{
    normalized_wait_timeout_ms, wait_for_session_with_query, WaitForSessionResult,
};

pub(super) fn adjust_session_status_info_for_query(
    state_machine: &cc_panes_core::services::SessionStateMachine,
    status: &mut SessionStatusInfo,
) {
    let effective = state_machine.status_for_query(&status.session_id, status.status);
    if effective != status.status {
        status.status = effective;
        status.current_tool_name = None;
        status.current_tool_use_id = None;
        status.current_tool_summary = None;
    }
}

pub(super) fn resolve_caller_session_id(
    state: &AppState,
    extensions: &Extensions,
) -> std::result::Result<String, String> {
    resolve_caller_session_id_for(state, extensions, "send_to_worker")
}

pub(super) fn resolve_caller_session_id_for(
    state: &AppState,
    extensions: &Extensions,
    operation: &str,
) -> std::result::Result<String, String> {
    let launch_id = caller_launch_id_from_extensions(extensions)
        .ok_or_else(|| format!("拒绝 {}：调用方缺少 launchId 身份上下文", operation))?;
    if let Some(session_id) = state
        .terminal_backend
        .backend()
        .find_session_id_by_launch_id(&launch_id)
        .map_err(|error| format!("解析调用方 launchId 失败: {}", error))?
    {
        return Ok(session_id);
    }
    state
        .launch_history_service
        .find_by_launch_id(&launch_id)
        .map_err(|error| format!("查询调用方 launch history 失败: {}", error))?
        .and_then(|record| record.pty_session_id)
        .ok_or_else(|| {
            format!(
                "拒绝 {}：launchId '{}' 未关联活动会话",
                operation, launch_id
            )
        })
}

/// Status as reported to MCP callers, plus the visible approval question when a
/// hook-less CLI is blocked on an approval dialog (issue #64-#4).
pub(super) struct QueriedSessionStatus {
    pub(super) info: SessionStatusInfo,
    pub(super) pending_approval: Option<String>,
}

/// Upgrades a live status to `waitingInput` when the rendered screen currently
/// shows an approval dialog. Output read failures keep the original status.
async fn probe_pending_approval(state: &AppState, info: &mut SessionStatusInfo) -> Option<String> {
    if !pending_approval::status_may_hide_approval(info.status) {
        return None;
    }
    let sid = info.session_id.clone();
    let output = backend_call(state, move |backend| {
        backend.get_session_output(&sid, pending_approval::APPROVAL_SCAN_LINES)
    })
    .await
    .ok()?;
    let prompt = pending_approval::detect_pending_approval(&output.lines)?;
    info.status = SessionStatus::WaitingInput;
    Some(prompt)
}

pub(super) async fn query_all_session_statuses(
    state: &AppState,
) -> std::result::Result<Vec<SessionStatusInfo>, String> {
    let mut statuses = backend_call(state, |backend| backend.get_all_status()).await?;
    for status in &mut statuses {
        adjust_session_status_info_for_query(&state.session_state_machine, status);
    }
    Ok(statuses)
}

pub(super) async fn query_all_session_statuses_detailed(
    state: &AppState,
) -> std::result::Result<Vec<QueriedSessionStatus>, String> {
    let statuses = backend_call(state, |backend| backend.get_all_status()).await?;
    let mut result = Vec::with_capacity(statuses.len());
    for mut info in statuses {
        adjust_session_status_info_for_query(&state.session_state_machine, &mut info);
        let pending_approval = probe_pending_approval(state, &mut info).await;
        result.push(QueriedSessionStatus {
            info,
            pending_approval,
        });
    }
    Ok(result)
}

pub(super) async fn query_session_status_detailed(
    state: &AppState,
    session_id: &str,
) -> std::result::Result<Option<QueriedSessionStatus>, String> {
    let sid = session_id.to_string();
    let status = backend_call(state, move |backend| backend.get_session_status(&sid)).await?;
    let Some(mut info) = status else {
        return Ok(None);
    };
    adjust_session_status_info_for_query(&state.session_state_machine, &mut info);
    let pending_approval = probe_pending_approval(state, &mut info).await;
    Ok(Some(QueriedSessionStatus {
        info,
        pending_approval,
    }))
}

pub(super) async fn query_session_status(
    state: &AppState,
    session_id: &str,
) -> std::result::Result<Option<SessionStatusInfo>, String> {
    Ok(query_session_status_detailed(state, session_id)
        .await?
        .map(|status| status.info))
}

/// MCP JSON for one session. Tool fields are only present while a tool is
/// running / awaiting permission, so callers can tell what a blocked worker wants.
pub(super) fn session_status_json(status: &QueriedSessionStatus) -> serde_json::Value {
    let info = &status.info;
    let mut value = serde_json::json!({
        "sessionId": info.session_id,
        "status": info.status,
        "lastOutputAt": info.last_output_at,
    });
    for (key, field) in [
        ("currentToolName", &info.current_tool_name),
        ("currentToolSummary", &info.current_tool_summary),
        ("pendingApproval", &status.pending_approval),
    ] {
        if let Some(field) = field {
            value[key] = serde_json::Value::String(field.clone());
        }
    }
    if let Some(exit_code) = info.exit_code {
        value["exitCode"] = serde_json::json!(exit_code);
    }
    value
}

pub(super) async fn query_session_status_for_automatic_submit(
    state: &CollabCtx,
    session_id: &str,
) -> std::result::Result<Option<SessionStatus>, String> {
    let sid = session_id.to_string();
    let status = backend_call_for_state(state.terminal_backend.clone(), move |backend| {
        backend.get_session_status(&sid)
    })
    .await?;
    Ok(status.map(|status| {
        state.session_state_machine.status_for_automatic_submit(
            &status.session_id,
            status.status,
            status.last_output_at,
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;

    #[test]
    fn session_status_json_reports_pending_approval_and_tool_fields() {
        let mut info = wait_test_status("pty-1", SessionStatus::WaitingInput);
        info.current_tool_name = Some("mcp__ccpanes__update_task_binding".to_string());
        let status = QueriedSessionStatus {
            info,
            pending_approval: Some("Allow the ccpanes MCP server to run tool \"x\"?".to_string()),
        };
        let value = session_status_json(&status);
        assert_eq!(value["status"], "waitingInput");
        assert_eq!(
            value["currentToolName"],
            "mcp__ccpanes__update_task_binding"
        );
        assert_eq!(
            value["pendingApproval"],
            "Allow the ccpanes MCP server to run tool \"x\"?"
        );
        assert!(value.get("currentToolSummary").is_none());

        let plain = QueriedSessionStatus {
            info: wait_test_status("pty-2", SessionStatus::Idle),
            pending_approval: None,
        };
        let value = session_status_json(&plain);
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["lastOutputAt", "sessionId", "status"]);
    }

    // ---- docs/121 3.2 特征测试：wait 观测搬进 core 之前锁住现状 ----
}
