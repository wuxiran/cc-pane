//! worker 的权限请求先给 leader 审（docs/120 Phase 2）。
//!
//! 只在「设置 → 编排：leader 代审 worker 权限请求」开启、且请求来自挂在 leader 下的 Claude worker 时生效：
//! 1. hook 的快请求（`/api/task-queue/permission-request`，750ms）照旧；我们决定转给 leader 时回
//!    `202 {held, requestId}`，并给 leader 投一行 `[worker-permission]`。
//! 2. hook 再调 `/api/task-queue/permission-request/wait` 最多等 [`HOLD_SECS`]，leader 用
//!    `answer_worker_permission` 批准 / 拒绝（拒绝带理由，worker 会看到）。
//! 3. 超时或 leader 不回 → 204，Claude 照常弹框给用户。普通会话完全走老路径，不多等一毫秒。
use super::*;
use std::sync::OnceLock;
use tokio::sync::oneshot;

/// leader 最多替用户挡多久；之后照常弹给用户。
pub(super) const HOLD_SECS: u64 = 120;
pub(super) const WAIT_PATH: &str = "/api/task-queue/permission-request/wait";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PermissionVerdict {
    Allow,
    Deny(String),
}

struct HeldPermission {
    leader_binding_id: String,
    sender: Option<oneshot::Sender<PermissionVerdict>>,
    receiver: Option<oneshot::Receiver<PermissionVerdict>>,
}

fn held() -> &'static Mutex<HashMap<String, HeldPermission>> {
    static HELD: OnceLock<Mutex<HashMap<String, HeldPermission>>> = OnceLock::new();
    HELD.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 登记一个待 leader 决定的请求，返回 requestId。
pub(super) fn hold(leader_binding_id: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let (sender, receiver) = oneshot::channel();
    held().lock().unwrap_or_else(|e| e.into_inner()).insert(
        id.clone(),
        HeldPermission {
            leader_binding_id: leader_binding_id.to_string(),
            sender: Some(sender),
            receiver: Some(receiver),
        },
    );
    // hook 进程若在 202 之后就死了（没来 wait），别让登记永久留着。
    let stale = id.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(HOLD_SECS + 30)).await;
        held()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&stale);
    });
    id
}

/// hook 侧等待 leader 的决定；超时（或请求不存在）返回 None 并清掉登记。
pub(super) async fn wait(
    request_id: &str,
    timeout: std::time::Duration,
) -> Option<PermissionVerdict> {
    let receiver = held()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_mut(request_id)
        .and_then(|entry| entry.receiver.take())?;
    let verdict = tokio::time::timeout(timeout, receiver)
        .await
        .ok()
        .and_then(Result::ok);
    held()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(request_id);
    verdict
}

/// leader 作答。只有该请求所属 leader 能答；已超时 / 已答过返回错误。
pub(super) fn answer(
    request_id: &str,
    caller_leader_binding_id: &str,
    verdict: PermissionVerdict,
) -> Result<(), String> {
    let mut map = held().lock().unwrap_or_else(|e| e.into_inner());
    let Some(entry) = map.get_mut(request_id) else {
        return Err("这个请求已超时转给用户，或已经答过了".into());
    };
    if entry.leader_binding_id != caller_leader_binding_id {
        return Err("只有该 worker 的 leader 能审批这个请求".into());
    }
    let sender = entry
        .sender
        .take()
        .ok_or_else(|| "这个请求已经答过了".to_string())?;
    sender
        .send(verdict)
        .map_err(|_| "这个请求已超时转给用户".to_string())
}

/// 工具输入的一行摘要：Bash 取命令，文件类取路径，其余取 JSON。
pub(super) fn tool_input_summary(tool_name: &str, input: &serde_json::Value) -> String {
    let pick = |key: &str| input.get(key).and_then(serde_json::Value::as_str);
    let text = match tool_name {
        "Bash" => pick("command").map(str::to_string),
        "Edit" | "Write" | "MultiEdit" | "Read" | "NotebookEdit" => pick("file_path")
            .or(pick("notebook_path"))
            .map(str::to_string),
        "WebFetch" => pick("url").map(str::to_string),
        _ => None,
    }
    .unwrap_or_else(|| input.to_string());
    sanitize_pty_line(&text, 400)
}

pub(super) fn leader_notice_text(
    request_id: &str,
    worker: &TaskBinding,
    tool_name: &str,
    input: &serde_json::Value,
) -> String {
    format!(
        "[worker-permission] request={request_id} worker={} title={} 想执行 {tool_name}：{}\n→ 在任务范围内且安全就 answer_worker_permission(requestId=\"{request_id}\", decision=\"allow\")；不该做就 decision=\"deny\" 并在 reason 里告诉它该怎么改；拿不准就别回，{HOLD_SECS} 秒后会转给用户确认。",
        worker.id,
        sanitize_pty_line(&worker.title, 80),
        tool_input_summary(tool_name, input),
    )
}

/// Claude PermissionRequest hook 的决定 JSON。
pub(super) fn verdict_hook_output(verdict: &PermissionVerdict) -> serde_json::Value {
    match verdict {
        PermissionVerdict::Allow => serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": "PermissionRequest",
                "decision": { "behavior": "allow" }
            }
        }),
        PermissionVerdict::Deny(reason) => serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": "PermissionRequest",
                "decision": { "behavior": "deny", "message": format!("leader 拒绝：{reason}") }
            }
        }),
    }
}

/// 是否把这个请求转给 leader：开关开着、Claude worker、有 live 的 PTY leader、不是提问工具。
/// 返回 (worker, leader_binding_id)。
pub(super) fn route_to_leader(
    state: &AppState,
    session_id: &str,
    cli_tool: &str,
    payload: &serde_json::Value,
) -> Option<(TaskBinding, String, String, serde_json::Value)> {
    if cli_tool != "claude"
        || !state
            .settings_service
            .get_settings()
            .orchestrator
            .leader_reviews_worker_permissions
    {
        return None;
    }
    use cc_cli_adapters::CliToolAdapter;
    let request = cc_cli_adapters::ClaudeAdapter::new()
        .validate_permission_request(payload)
        .ok()?;
    if request.tool_name == "AskUserQuestion" {
        return None;
    }
    let worker = state
        .task_binding_service
        .find_by_session_id(session_id)
        .ok()??;
    let leader_id = worker.parent_id.clone()?;
    let leader = state.task_binding_service.get(&leader_id).ok()??;
    let leader_session = leader.session_id.as_deref()?;
    if leader_session.starts_with(DSH_LEADER_PREFIX) {
        return None;
    }
    let live = state
        .terminal_backend
        .backend()
        .get_session_status(leader_session)
        .ok()
        .flatten()
        .is_some_and(|status| !status.status.is_terminal());
    if !live {
        return None;
    }
    Some((worker, leader_id, request.tool_name, request.tool_input))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WaitRequest {
    request_id: String,
}

pub(super) async fn handle_wait(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<WaitRequest>,
) -> Response {
    if !verify_token(&headers, &state.token.current()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match wait(
        &request.request_id,
        std::time::Duration::from_secs(HOLD_SECS),
    )
    .await
    {
        Some(verdict) => (StatusCode::OK, Json(verdict_hook_output(&verdict))).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn leader_verdict_reaches_the_waiting_hook() {
        let id = hold("leader-1");
        assert!(answer(&id, "someone-else", PermissionVerdict::Allow).is_err());
        let waiter = tokio::spawn({
            let id = id.clone();
            async move { wait(&id, std::time::Duration::from_secs(5)).await }
        });
        tokio::task::yield_now().await;
        answer(&id, "leader-1", PermissionVerdict::Deny("先跑测试".into())).unwrap();
        assert_eq!(
            waiter.await.unwrap(),
            Some(PermissionVerdict::Deny("先跑测试".into()))
        );
        assert!(answer(&id, "leader-1", PermissionVerdict::Allow).is_err());
    }

    #[tokio::test]
    async fn unanswered_request_times_out_to_the_user() {
        let id = hold("leader-1");
        assert_eq!(wait(&id, std::time::Duration::from_millis(20)).await, None);
        assert!(answer(&id, "leader-1", PermissionVerdict::Allow).is_err());
    }

    #[test]
    fn hook_output_and_notice_shapes() {
        let deny = verdict_hook_output(&PermissionVerdict::Deny("别删".into()));
        assert_eq!(deny["hookSpecificOutput"]["decision"]["behavior"], "deny");
        assert_eq!(
            deny["hookSpecificOutput"]["decision"]["message"],
            "leader 拒绝：别删"
        );
        let worker: TaskBinding = serde_json::from_value(serde_json::json!({
            "id": "w1", "title": "fix", "role": "worker", "projectPath": "/r", "cliTool": "claude",
            "status": "running", "progress": 0, "sortOrder": 0, "createdAt": "n", "updatedAt": "n"
        }))
        .unwrap();
        let notice = leader_notice_text(
            "r1",
            &worker,
            "Bash",
            &serde_json::json!({"command": "rm -rf target"}),
        );
        assert!(notice.starts_with("[worker-permission] request=r1 worker=w1"));
        assert!(notice.contains("想执行 Bash：rm -rf target"));
        assert!(notice.contains("answer_worker_permission(requestId=\"r1\""));
    }
}
