//! 从卡上开终端的精确绑定（launch id）测试。
use super::reconcile::SESSION_STARTED_CODE;
use super::test_support::service;
use super::*;
use crate::models::workbench::CreateWorkbenchTaskRequest;
use crate::services::terminal_service::SessionStatus;
use chrono::Duration;

fn manual(svc: &WorkbenchService, title: &str) -> String {
    svc.create_task(CreateWorkbenchTaskRequest {
        title: title.into(),
        project_path: "/repo/a".into(),
        pending_cli: Some("claude".into()),
        origin: Some("user".into()),
        ..Default::default()
    })
    .unwrap()
    .id
}

#[test]
fn launch_from_card_beats_the_claim_fallback() {
    let (svc, env) = service();
    let older = manual(&svc, "先建的卡");
    let newer = manual(&svc, "后建的卡");
    // 不登记的话，认领兜底会挑最近准备好的那张（newer）
    svc.expect_launch(&older, "launch-1").unwrap();
    env.agent("s1", "claude", "/repo/a");
    env.launched_as("s1", "launch-1");

    let task = svc.note_prompt("s1", Some("开始干活")).unwrap().unwrap();

    assert_eq!(task, older);
    // 另一张卡还在等认领
    env.agent("s2", "claude", "/repo/a");
    assert_eq!(svc.note_prompt("s2", Some("另一件")).unwrap(), Some(newer));
}

#[test]
fn launch_from_card_works_even_with_a_different_cli() {
    let (svc, env) = service();
    let card = manual(&svc, "用 codex 试试");
    svc.expect_launch(&card, "launch-x").unwrap();
    env.agent("s1", "codex", "/repo/a");
    env.launched_as("s1", "launch-x");
    assert_eq!(svc.note_prompt("s1", Some("跑一下")).unwrap(), Some(card));
}

#[test]
fn silent_session_from_card_is_attached_on_reconcile() {
    let (svc, env) = service();
    let card = manual(&svc, "排查卡顿");
    svc.expect_launch(&card, "launch-2").unwrap();
    env.agent("s1", "claude", "/repo/a");
    env.launched_as("s1", "launch-2");
    env.status("s1", SessionStatus::Initializing);

    assert_eq!(svc.reconcile_live().unwrap(), vec![card.clone()]);

    let thread = svc.get_thread(&card).unwrap().unwrap();
    assert_eq!(thread.sessions.len(), 1);
    assert_eq!(thread.sessions[0].turns, 0);
    assert!(thread
        .timeline
        .iter()
        .any(|entry| entry.code.as_deref() == Some(SESSION_STARTED_CODE)));
    // 第一句话进来记成目标
    svc.note_prompt("s1", Some("看看 profile")).unwrap();
    let thread = svc.get_thread(&card).unwrap().unwrap();
    assert!(thread.timeline.iter().any(|entry| entry.kind == "goal"));
    assert_eq!(thread.sessions[0].turns, 1);
}

#[test]
fn registration_is_consumed_once() {
    let (svc, env) = service();
    let card = manual(&svc, "一次性");
    svc.expect_launch(&card, "launch-3").unwrap();
    env.agent("s1", "claude", "/repo/a");
    env.launched_as("s1", "launch-3");
    assert_eq!(
        svc.note_prompt("s1", Some("a")).unwrap(),
        Some(card.clone())
    );
    // 同一个 launch id 不会再把别的会话拉过去
    svc.note_session_cleared("s1").unwrap();
    let next = svc.note_prompt("s1", Some("新话题")).unwrap().unwrap();
    assert_ne!(next, card);
}

#[test]
fn expired_or_deleted_registrations_fall_back() {
    let (svc, env) = service();
    let card = manual(&svc, "过期");
    let long_ago = Utc::now() - Duration::minutes(EXPECTED_LAUNCH_TTL_MINUTES + 1);
    svc.expect_launch_at(&card, "launch-old", long_ago).unwrap();
    env.agent("s1", "codex", "/repo/a");
    env.launched_as("s1", "launch-old");
    let task = svc.note_prompt("s1", Some("x")).unwrap().unwrap();
    assert_ne!(task, card, "过期登记不生效（codex 也认领不了 claude 卡）");

    let gone = manual(&svc, "删掉的卡");
    svc.expect_launch(&gone, "launch-gone").unwrap();
    svc.delete_task(&gone).unwrap();
    env.agent("s2", "codex", "/repo/a");
    env.launched_as("s2", "launch-gone");
    let task = svc.note_prompt("s2", Some("y")).unwrap().unwrap();
    assert_ne!(task, gone);
}

#[test]
fn expect_launch_rejects_unknown_task_and_ignores_blank_id() {
    let (svc, _env) = service();
    assert!(svc.expect_launch("nope", "launch-1").is_err());
    let card = manual(&svc, "空 id");
    assert!(svc.expect_launch(&card, "  ").is_ok());
}

// ============ 手动拆分（同一文件：都是「用户直接指定会话归属」） ============

#[test]
fn split_session_moves_later_turns_to_a_new_following_task() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let first = svc.note_prompt("s1", Some("修登录")).unwrap().unwrap();
    svc.note_prompt("s1", Some("再看看注册")).unwrap();

    let split = svc.split_session(&first, "s1", "注册页改版").unwrap();

    assert_eq!(split.title, "注册页改版");
    assert_eq!(split.relations.follows.as_deref(), Some(first.as_str()));
    let how = split
        .relations
        .split
        .as_ref()
        .map(|split| split.how.as_str());
    assert_eq!(how, Some("user"));
    assert_eq!(split.sessions[0].range.from, "turn:2");
    let old = svc.get_thread(&first).unwrap().unwrap();
    assert_eq!(old.sessions[0].range.to.as_deref(), Some("turn:2"));
    assert!(old
        .timeline
        .iter()
        .any(|entry| entry.code.as_deref() == Some("split_out")));
    // 之后的 prompt 记在新任务上
    assert_eq!(
        svc.note_prompt("s1", Some("改按钮")).unwrap(),
        Some(split.id)
    );
}

#[test]
fn split_session_requires_the_session_to_be_in_that_task() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    env.agent("s2", "claude", "/repo/b");
    let first = svc.note_prompt("s1", Some("a")).unwrap().unwrap();
    svc.note_prompt("s2", Some("b")).unwrap();
    assert!(svc.split_session(&first, "s2", "x").is_err());
    assert!(svc.split_session(&first, "s1", "  ").is_err());
}
