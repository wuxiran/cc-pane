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

#[test]
fn resume_alert_uses_only_matching_failed_pty() {
    use cc_panes_core::repository::{Database, HistoryRepository};
    let repo = Arc::new(HistoryRepository::new(Arc::new(
        Database::new_in_memory().unwrap(),
    )));
    repo.add_with_pty_session(
        "launch", "p", "/p", "pty", "claude", "local", None, None, None, None, None, None, None,
        None, None, None,
    )
    .unwrap();
    let history = LaunchHistoryService::new(repo);
    assert!(resume_failure(&history, "pty").is_none());
    let reason = "resumeLaunchFailed: resumeId=r, matchedPattern=cannot resume";
    history
        .mark_launch_failed_by_pty("pty", reason, None)
        .unwrap();
    assert_eq!(resume_failure(&history, "pty").as_deref(), Some(reason));
    assert!(resume_failure(&history, "other").is_none());
}
