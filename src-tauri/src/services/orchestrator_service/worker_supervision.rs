//! 协同兜底（docs/120）：让 leader 不必轮询，也不会被沉默的 worker 晾着。
//!
//! - worker 在进行中就退出、没上报结果 → 以 `[worker-report] status=failed` 叫醒 leader，
//!   附第几次尝试与下一步（`retry_task` 原样重派 / 熔断后交给用户）。
//! - 同一任务（沿 `metadata.ui.retryOf` 串起来的重派链）失败满 [`MAX_TASK_ATTEMPTS`] 次即熔断，
//!   `retry_task` 拒绝再派。
//! - worker 长时间没有任何 hook 事件（思考 10 分钟 / 工具 15 分钟）→ 给 leader 发一次
//!   `[worker-alert]`，同一段沉默只报一次。
use super::*;
use crate::models::task_binding::TaskBindingQuery;
use std::collections::HashSet;

/// 同一任务最多尝试几次（含首次）；满了熔断，交给用户决定。
pub(super) const MAX_TASK_ATTEMPTS: usize = 3;
const OBSERVER_KEY: &str = "orchestrator.worker-supervision";
const STALL_SCAN_SECS: u64 = 60;
pub(super) const STALL_THINKING_SECS: u64 = 10 * 60;
pub(super) const STALL_TOOL_SECS: u64 = 15 * 60;
/// 重派链的防御性上限（metadata 被手改成环时不至于死循环）。
const MAX_CHAIN_WALK: usize = 32;

fn retry_of(binding: &TaskBinding) -> Option<String> {
    binding
        .metadata
        .as_ref()?
        .pointer("/ui/retryOf")?
        .as_str()
        .map(str::to_string)
}

/// 这是同一任务的第几次尝试：沿 `metadata.ui.retryOf` 往上数（含自己）。
pub(super) fn task_attempts(
    service: &crate::services::TaskBindingService,
    binding: &TaskBinding,
) -> usize {
    let mut count = 1;
    let mut seen = HashSet::from([binding.id.clone()]);
    let mut next = retry_of(binding);
    while let Some(id) = next {
        if count >= MAX_CHAIN_WALK || !seen.insert(id.clone()) {
            break;
        }
        match service.get(&id) {
            Ok(Some(previous)) => {
                count += 1;
                next = retry_of(&previous);
            }
            _ => break,
        }
    }
    count
}

/// 未上报退出时给 leader 的说明：发生了什么 + 下一步该怎么做。
pub(super) fn unreported_exit_summary(
    binding: &TaskBinding,
    attempts: usize,
    retryable: bool,
) -> String {
    let exit = match binding.exit_code {
        Some(-1) => "被关闭".to_string(),
        Some(code) => format!("exit={code}"),
        None => "exit=?".to_string(),
    };
    let head = format!(
        "worker 会话已退出（{exit}），没有上报结果（第 {attempts}/{MAX_TASK_ATTEMPTS} 次尝试）。"
    );
    if attempts >= MAX_TASK_ATTEMPTS {
        format!(
            "{head}同一任务已连续失败 {MAX_TASK_ATTEMPTS} 次，已熔断：不要再重派，把情况和你的判断告诉用户，由用户决定。"
        )
    } else if retryable {
        format!(
            "{head}可调用 retry_task(bindingId=\"{}\") 原样重派，或调整任务后用 dispatch_task 改派，或自己接手。",
            binding.id
        )
    } else {
        format!("{head}它不是 dispatch_task 派出的，无法原样重派：需要的话重新派发，或自己接手。")
    }
}

/// 注册「未上报退出」回调并启动卡住巡检；返回的任务在 orchestrator 停止时 abort。
pub(super) fn install(state: AppState) -> Vec<tokio::task::JoinHandle<()>> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<TaskBinding>();
    // 回调在 spawn_blocking 线程里同步执行，只做投递；重活在本 runtime 的任务里。
    state.task_binding_service.set_unreported_exit_observer(
        OBSERVER_KEY,
        Arc::new(move |binding: &TaskBinding| {
            let _ = tx.send(binding.clone());
        }),
    );
    let report_runtime = ReportRuntime::from_app_state(&state);
    let exits = tokio::spawn(async move {
        while let Some(binding) = rx.recv().await {
            report_unreported_exit(report_runtime.clone(), binding).await;
        }
    });
    let stalls = tokio::spawn(run_stall_monitor(state));
    vec![exits, stalls]
}

pub(super) async fn report_unreported_exit(runtime: ReportRuntime, binding: TaskBinding) {
    let attempts = task_attempts(&runtime.task_binding_service, &binding);
    let retryable = dispatch_envelope_from_binding(&binding).is_ok();
    let mut worker = binding;
    worker.completion_summary = Some(unreported_exit_summary(&worker, attempts, retryable));
    let result = send_worker_report_to_leader_with_attempt(runtime, worker.clone(), 0).await;
    info!(
        worker_id = %worker.id,
        attempts,
        retryable,
        result = ?result,
        "[supervision] unreported worker exit reported to leader"
    );
}

/// 卡住判定：只看 hook 事件（`updated_at`）。PTY 输出不算进展——Claude 的 spinner 每秒重绘。
pub(super) fn stall_threshold_secs(status: SessionStatus) -> Option<u64> {
    match status {
        SessionStatus::Thinking | SessionStatus::Compacting => Some(STALL_THINKING_SECS),
        SessionStatus::ToolRunning => Some(STALL_TOOL_SECS),
        _ => None,
    }
}

pub(super) fn stall_alert_text(
    worker: &TaskBinding,
    quiet_minutes: u64,
    status: SessionStatus,
    tool: Option<&str>,
) -> String {
    let doing = match (status, tool) {
        (SessionStatus::ToolRunning, Some(tool)) => format!("工具 {tool} 运行中"),
        (SessionStatus::ToolRunning, None) => "工具运行中".to_string(),
        (SessionStatus::Compacting, _) => "压缩上下文中".to_string(),
        _ => "思考中".to_string(),
    };
    format!(
        "[worker-alert] id={} title={} 已 {quiet_minutes} 分钟没有新进展（{doing}）。可以 get_session_output 看看；卡死了就 send_to_worker 提醒，或 kill_session 后 retry_task；正常的长任务就继续等，本段沉默不会再提醒。",
        worker.id,
        sanitize_pty_line(&worker.title, 80),
    )
}

async fn run_stall_monitor(state: AppState) {
    let mut alerted: HashMap<String, u64> = HashMap::new();
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(STALL_SCAN_SECS));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval.tick().await;
    loop {
        interval.tick().await;
        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        scan_stalls_once(&state, &mut alerted, now_ms).await;
    }
}

async fn scan_stalls_once(state: &AppState, alerted: &mut HashMap<String, u64>, now_ms: u64) {
    let running = match state.task_binding_service.query(TaskBindingQuery {
        status: Some(TaskBindingStatus::Running),
        limit: Some(500),
        ..Default::default()
    }) {
        Ok(result) => result.items,
        Err(error) => {
            warn!(%error, "[supervision] stall scan could not list running workers");
            return;
        }
    };
    let mut live = HashSet::new();
    for worker in running {
        let (Some(parent_id), Some(session_id)) =
            (worker.parent_id.clone(), worker.session_id.clone())
        else {
            continue;
        };
        live.insert(session_id.clone());
        let Some(snapshot) = state.session_state_machine.snapshot(&session_id) else {
            continue;
        };
        let Some(threshold) = stall_threshold_secs(snapshot.status) else {
            alerted.remove(&session_id);
            continue;
        };
        let quiet_ms = now_ms.saturating_sub(snapshot.updated_at);
        if quiet_ms < threshold * 1000 || alerted.get(&session_id) == Some(&snapshot.updated_at) {
            continue;
        }
        alerted.insert(session_id.clone(), snapshot.updated_at);
        let text = stall_alert_text(
            &worker,
            quiet_ms / 60_000,
            snapshot.status,
            snapshot.current_tool_name.as_deref(),
        );
        let _ = notify_leader(state, &parent_id, &worker, text).await;
    }
    alerted.retain(|session_id, _| live.contains(session_id));
}

/// 给 leader 会话投一行通知：走 tab 消息同一条队列——leader 空闲才提交，
/// 忙或正在弹权限框时排队，不往对话框里按回车。
pub(super) async fn notify_leader(
    state: &AppState,
    leader_id: &str,
    worker: &TaskBinding,
    text: String,
) -> Result<(), String> {
    let leader = match state.task_binding_service.get(leader_id) {
        Ok(Some(leader)) => leader,
        Ok(None) => return Err("leader binding not found".into()),
        Err(error) => return Err(error.to_string()),
    };
    let Some(leader_session_id) = leader.session_id.clone() else {
        return Err("leader has no live session".into());
    };
    if leader_session_id.starts_with(DSH_LEADER_PREFIX) {
        // dsh leader 没有 PTY 队列；它靠 worker-report 的 session.prompt 通道，这里不重复造。
        return Err("leader is a dsh session without a terminal queue".into());
    }
    let directive = PendingDirective {
        id: uuid::Uuid::new_v4().to_string(),
        kind: DirectiveKind::TabMessage,
        leader_binding_id: String::new(),
        worker_binding_id: String::new(),
        worker_session_id: leader_session_id,
        workspace_id: worker.workspace_name.clone().unwrap_or_default(),
        message: text,
        submit: true,
        attempt: 0,
        queued_at: std::time::Instant::now(),
        tab_route: None,
    };
    match dispatch_directive(
        DirectiveRuntime::from_app_state(state),
        directive,
        DirectiveDeliverySource::Initial,
    )
    .await
    {
        DirectiveAttempt::Failed(error) => {
            warn!(worker_id = %worker.id, leader_id, error, "[supervision] leader notice failed");
            Err(error)
        }
        DirectiveAttempt::Delivered | DirectiveAttempt::Queued => Ok(()),
    }
}

/// worker 问 leader 的一条消息。leader 能从任务推出答案就自己答，推不出才问用户。
pub(super) fn worker_question_text(
    worker: &TaskBinding,
    question: &str,
    options: &[String],
    recommended: Option<&str>,
) -> String {
    let session = worker.session_id.as_deref().unwrap_or("?");
    let mut text = format!(
        "[worker-question] id={} session={session} title={}\n问：{}",
        worker.id,
        sanitize_pty_line(&worker.title, 80),
        question.trim().chars().take(2000).collect::<String>(),
    );
    let options: Vec<_> = options
        .iter()
        .map(|o| o.trim())
        .filter(|o| !o.is_empty())
        .collect();
    if !options.is_empty() {
        let list = options
            .iter()
            .enumerate()
            .map(|(index, option)| format!("{}) {option}", index + 1))
            .collect::<Vec<_>>()
            .join("  ");
        text.push_str(&format!("\n选项：{list}"));
    }
    if let Some(recommended) = recommended.map(str::trim).filter(|r| !r.is_empty()) {
        text.push_str(&format!("（worker 推荐：{recommended}）"));
    }
    text.push_str(&format!(
        "\n→ 能从任务和用户的指示推出答案，就直接回答：send_to_worker(workerSessionId=\"{session}\", message=\"…\")。推不出来，或涉及删数据、花钱、对外发布等不可逆操作，再问用户（带上选项和你的推荐），拿到答案后同样 send_to_worker 转告。"
    ));
    text
}

/// 被派出的 worker 追加到首条 prompt 末尾的协作约定（只在目标 CLI 能用 CC-Panes MCP 时）。
pub(super) fn worker_etiquette(binding_id: &str) -> String {
    format!(
        "\n\n---\n（CC-Panes 协作）你是 leader 派出的 worker（任务绑定 {binding_id}）。需要别人拍板的问题调用 ask_leader(question, options?, recommended?) 问 leader，然后结束本轮等它用 [leader-directive] 回复；不要用 AskUserQuestion，也不要轮询。做完或做不下去时调用 update_task_binding(id=\"{binding_id}\", status=\"completed\" 或 \"failed\", completionSummary=…)。"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(id: &str, exit_code: Option<i32>) -> TaskBinding {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": "implement login", "role": "worker", "projectPath": "/repo", "cliTool": "codex",
            "status": "failed", "progress": 0, "sortOrder": 0,
            "createdAt": "now", "updatedAt": "now", "exitCode": exit_code
        }))
        .expect("binding")
    }

    #[test]
    fn unreported_exit_summary_points_to_next_step() {
        let first = unreported_exit_summary(&binding("w1", Some(2)), 1, true);
        assert!(first.contains("exit=2") && first.contains("第 1/3 次"));
        assert!(first.contains("retry_task(bindingId=\"w1\")"));

        let manual = unreported_exit_summary(&binding("w1", None), 1, false);
        assert!(manual.contains("无法原样重派") && !manual.contains("retry_task"));

        let broken = unreported_exit_summary(&binding("w3", Some(-1)), 3, true);
        assert!(broken.contains("被关闭") && broken.contains("已熔断"));
        assert!(!broken.contains("retry_task("));
    }

    #[test]
    fn stall_thresholds_only_apply_to_busy_states() {
        assert_eq!(
            stall_threshold_secs(SessionStatus::Thinking),
            Some(STALL_THINKING_SECS)
        );
        assert_eq!(
            stall_threshold_secs(SessionStatus::ToolRunning),
            Some(STALL_TOOL_SECS)
        );
        assert_eq!(stall_threshold_secs(SessionStatus::Idle), None);
        assert_eq!(stall_threshold_secs(SessionStatus::WaitingInput), None);
    }

    #[test]
    fn worker_question_tells_the_leader_how_to_answer() {
        let mut worker = binding("w1", None);
        worker.session_id = Some("pty-9".into());
        let text = worker_question_text(
            &worker,
            "用 sqlite 还是 json 存？",
            &["sqlite".into(), " ".into(), "json".into()],
            Some("sqlite"),
        );
        assert!(text.starts_with("[worker-question] id=w1 session=pty-9"));
        assert!(text.contains("选项：1) sqlite  2) json（worker 推荐：sqlite）"));
        assert!(text.contains("send_to_worker(workerSessionId=\"pty-9\""));
        assert!(text.contains("再问用户"));
    }

    #[test]
    fn worker_etiquette_routes_questions_to_the_leader() {
        let text = worker_etiquette("b7");
        assert!(text.contains("ask_leader") && text.contains("不要用 AskUserQuestion"));
        assert!(text.contains("update_task_binding(id=\"b7\""));
    }

    #[test]
    fn stall_alert_names_the_tool_and_next_steps() {
        let text = stall_alert_text(
            &binding("w1", None),
            16,
            SessionStatus::ToolRunning,
            Some("Bash"),
        );
        assert!(text.starts_with("[worker-alert] id=w1 title=implement login 已 16 分钟"));
        assert!(text.contains("工具 Bash 运行中") && text.contains("retry_task"));
    }
}
