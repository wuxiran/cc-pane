//! 对账（`reconcile_live`）与转录解析测试。
use super::env::history_from_messages;
use super::reconcile::ADOPTED_CODE;
use super::test_support::{all, service, thread_of};
use super::*;
use crate::models::workbench::{CreateWorkbenchTaskRequest, WorkbenchSessionRole};
use crate::models::{TranscriptMessage, TranscriptRole};
use crate::services::terminal_service::SessionStatus;
use chrono::{TimeZone, Utc};

fn at(minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 1, 9, minute, 0).unwrap()
}

fn history(first: &str, turns: i64) -> SessionHistory {
    SessionHistory {
        first_prompt: Some(first.to_string()),
        last_prompt: Some(format!("{first}（最后一句）")),
        user_turns: turns,
    }
}

#[test]
fn live_session_with_history_becomes_a_task_without_waiting_for_a_prompt() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    env.status("s1", SessionStatus::Idle);
    env.history("s1", history("把导出改成流式", 4));

    let adopted = svc.reconcile_live_at(at(0)).unwrap();

    assert_eq!(adopted.len(), 1);
    let thread = thread_of(&svc, "s1");
    assert_eq!(thread.title, "把导出改成流式");
    assert_eq!(thread.origin, "auto");
    let session = &thread.sessions[0];
    assert_eq!(session.turns, 4);
    assert_eq!(
        session.last_prompt.as_deref(),
        Some("把导出改成流式（最后一句）")
    );
    assert_eq!(thread.timeline[0].kind, "goal");
    assert!(thread
        .timeline
        .iter()
        .any(|entry| entry.code.as_deref() == Some(ADOPTED_CODE)));
}

#[test]
fn reconcile_is_idempotent() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    env.status("s1", SessionStatus::Thinking);
    env.history("s1", history("修登录", 1));
    assert_eq!(svc.reconcile_live_at(at(0)).unwrap().len(), 1);
    assert!(svc.reconcile_live_at(at(1)).unwrap().is_empty());
    assert_eq!(svc.list_threads(&all()).unwrap().len(), 1);
}

#[test]
fn shell_exited_and_silent_sessions_are_not_adopted() {
    let (svc, env) = service();
    // 普通 shell：环境不给 context
    env.status("shell", SessionStatus::Idle);
    // 已退出的 agent
    env.agent("gone", "claude", "/repo/a");
    env.status("gone", SessionStatus::Exited);
    env.history("gone", history("旧事", 2));
    // 还没说过话的 agent：等它第一句
    env.agent("fresh", "codex", "/repo/a");
    env.status("fresh", SessionStatus::Initializing);

    assert!(svc.reconcile_live_at(at(0)).unwrap().is_empty());
    assert_eq!(svc.task_id_of_session("fresh").unwrap(), None);
}

#[test]
fn reconciled_session_claims_a_fresh_manual_card() {
    let (svc, env) = service();
    let created = svc
        .create_task(CreateWorkbenchTaskRequest {
            title: "补发版说明".into(),
            project_path: "/repo/a".into(),
            pending_cli: Some("claude".into()),
            origin: Some("user".into()),
            ..Default::default()
        })
        .unwrap();
    env.agent("s1", "claude", "/repo/a");
    env.status("s1", SessionStatus::Idle);
    env.history("s1", history("写 0.13 的 changelog", 1));

    let adopted = svc.reconcile_live_at(Utc::now()).unwrap();

    assert_eq!(adopted, vec![created.id.clone()]);
    let thread = svc.get_thread(&created.id).unwrap().unwrap();
    assert_eq!(thread.title, "补发版说明", "manual title stays");
    assert_eq!(thread.pending_cli, None);
    assert_eq!(thread.goal, None);
}

#[test]
fn reconciled_worker_joins_its_leaders_task_even_without_history() {
    let (svc, env) = service();
    env.agent("leader", "claude", "/repo/a");
    env.status("leader", SessionStatus::Idle);
    env.history("leader", history("拆三个 worker 做迁移", 2));
    env.agent("w1", "codex", "/repo/a");
    env.with_binding(
        "w1",
        BindingContext {
            id: "b-w1".into(),
            title: "迁移 A 表".into(),
            is_worker: true,
            parent_binding_id: None,
            parent_session_id: Some("leader".into()),
            todo_id: None,
        },
    );
    env.status("w1", SessionStatus::ToolRunning);

    svc.reconcile_live_at(at(0)).unwrap();

    let leader_task = svc.task_id_of_session("leader").unwrap();
    assert_eq!(svc.task_id_of_session("w1").unwrap(), leader_task);
    let thread = thread_of(&svc, "w1");
    let worker = thread
        .sessions
        .iter()
        .find(|row| row.session_id == "w1")
        .unwrap();
    assert_eq!(worker.role, WorkbenchSessionRole::Worker);
}

#[test]
fn session_after_clear_is_left_for_the_next_prompt() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    env.status("s1", SessionStatus::Idle);
    env.history("s1", history("第一件事", 1));
    svc.reconcile_live_at(at(0)).unwrap();
    svc.note_session_cleared("s1").unwrap();
    // /clear 之后等下一句话决定新任务，对账不抢先另建
    assert!(svc.reconcile_live_at(at(2)).unwrap().is_empty());
    assert_eq!(svc.list_threads(&all()).unwrap().len(), 1);
}

fn message(role: TranscriptRole, text: &str) -> TranscriptMessage {
    TranscriptMessage {
        id: text.to_string(),
        role,
        text: text.to_string(),
        tool_name: None,
        timestamp_ms: None,
    }
}

#[test]
fn transcript_history_counts_user_turns_and_trusts_first_only_when_complete() {
    let messages = vec![
        message(TranscriptRole::User, "第一句"),
        message(TranscriptRole::Assistant, "好的"),
        message(TranscriptRole::Tool, "ls"),
        message(TranscriptRole::User, "  "),
        message(TranscriptRole::User, "第二句"),
    ];
    let full = history_from_messages(&messages, true);
    assert_eq!(full.first_prompt.as_deref(), Some("第一句"));
    assert_eq!(full.last_prompt.as_deref(), Some("第二句"));
    assert_eq!(full.user_turns, 2);

    let tail = history_from_messages(&messages, false);
    assert_eq!(tail.first_prompt, None, "截断的转录不知道真正的第一句");
    assert_eq!(tail.last_prompt.as_deref(), Some("第二句"));
}
