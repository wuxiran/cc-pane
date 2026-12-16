use super::*;
use crate::models::CliTool;
use serde_json::json;

fn status(id: &str, status: &str, last_output_at: u64) -> SessionStatusInfo {
    serde_json::from_value(json!({
        "sessionId": id,
        "status": status,
        "lastOutputAt": last_output_at,
        "updatedAt": last_output_at,
    }))
    .expect("status json")
}

fn record(pty: Option<&str>, cli: &str, resume: &str) -> LaunchRecord {
    serde_json::from_value(json!({
        "id": 1,
        "projectId": "launch-x",
        "projectName": "p",
        "projectPath": "/p",
        "launchedAt": "2026-12-03T00:00:00Z",
        "ptySessionId": pty,
        "resumeSessionId": resume,
        "cliTool": cli,
        "runtimeKind": "local",
    }))
    .expect("record json")
}

#[test]
fn finds_tabless_live_pty_for_same_conversation() {
    let statuses = vec![status("pty-old", "idle", 10), status("other", "idle", 99)];
    let records = vec![record(Some("pty-old"), "claude", "conv")];
    assert_eq!(
        select_live_session_for_resume(&statuses, &records, "claude"),
        Some("pty-old".to_string())
    );
}

#[test]
fn ignores_exited_other_cli_and_unbound_records() {
    let statuses = vec![
        status("dead", "exited", 50),
        status("codex-pty", "idle", 60),
    ];
    let records = vec![
        record(Some("dead"), "claude", "conv"),
        record(Some("codex-pty"), "codex", "conv"),
        record(None, "claude", "conv"),
    ];
    assert_eq!(
        select_live_session_for_resume(&statuses, &records, "claude"),
        None
    );
}

#[test]
fn prefers_most_recently_active_when_several_are_alive() {
    let statuses = vec![status("a", "idle", 10), status("b", "thinking", 20)];
    let records = vec![
        record(Some("a"), "claude", "conv"),
        record(Some("b"), "claude", "conv"),
    ];
    assert_eq!(
        select_live_session_for_resume(&statuses, &records, "claude"),
        Some("b".to_string())
    );
}

fn request(resume: Option<&str>) -> CreateSessionRequest {
    serde_json::from_value(json!({
        "projectPath": "/p",
        "cols": 80,
        "rows": 24,
        "cliTool": "claude",
        "resumeId": resume,
    }))
    .expect("request json")
}

#[test]
fn dedupe_key_only_for_plain_cli_resumes() {
    assert_eq!(
        resume_dedupe_key(&request(Some(" conv "))),
        Some(("claude".to_string(), "conv".to_string()))
    );
    assert_eq!(resume_dedupe_key(&request(None)), None);
    assert_eq!(resume_dedupe_key(&request(Some("  "))), None);

    let mut restore = request(Some("conv"));
    restore.expected_saved_session_id = Some("pty".into());
    assert_eq!(resume_dedupe_key(&restore), None);

    let mut fork = request(Some("conv"));
    fork.adapter_options = Some(HashMap::from([(
        "forkSessionId".to_string(),
        json!("conv"),
    )]));
    assert_eq!(resume_dedupe_key(&fork), None);

    let mut shell = request(Some("conv"));
    shell.cli_tool = CliTool::None;
    assert_eq!(resume_dedupe_key(&shell), None);
}

#[tokio::test]
async fn same_conversation_requests_are_serialized() {
    let first = resume_launch_lock("claude", "conv-lock");
    let guard = first.lock().await;
    let second = resume_launch_lock("CLAUDE", "conv-lock");
    assert!(Arc::ptr_eq(&first, &second));
    assert!(second.try_lock().is_err());
    drop(guard);
    assert!(second.try_lock().is_ok());
    let other = resume_launch_lock("claude", "another");
    assert!(!Arc::ptr_eq(&first, &other));
}
