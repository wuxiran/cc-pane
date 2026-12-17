//! 任务脉络里会话的合并与展示清洗（thread.rs）。
use super::test_support::{all, service, FakeEnv};
use super::*;
use crate::services::terminal_service::SessionStatus;

fn agent_with_resume(env: &FakeEnv, session: &str, resume: Option<&str>) {
    env.agent(session, "claude", "/repo/a");
    env.contexts
        .lock()
        .unwrap()
        .get_mut(session)
        .unwrap()
        .resume_id = resume.map(str::to_string);
}

/// 宿主每次重启 / 恢复都给同一段对话换一个终端会话：详情里只该有一条。
#[test]
fn restarts_of_one_conversation_show_as_one_session() {
    let (svc, env) = service();
    agent_with_resume(&env, "t1", Some("conv-1"));
    let task = svc.note_prompt("t1", Some("做一个接口")).unwrap().unwrap();
    svc.note_prompt("t1", Some("加个排序")).unwrap();
    svc.note_prompt("t1", Some("部署吧")).unwrap();
    env.status("t1", SessionStatus::Exited);

    // 恢复出来又马上被打断的空壳
    agent_with_resume(&env, "t2", Some("conv-1"));
    svc.note_prompt("t2", Some("继续")).unwrap();
    env.status("t2", SessionStatus::Exited);

    // 现在活着的那个
    agent_with_resume(&env, "t3", Some("conv-1"));
    svc.note_prompt("t3", Some("最后一句")).unwrap();
    env.status("t3", SessionStatus::Idle);

    let thread = svc.get_thread(&task).unwrap().unwrap();
    assert_eq!(thread.sessions.len(), 1, "{:?}", thread.sessions);
    let session = &thread.sessions[0];
    assert!(session.alive);
    assert_eq!(
        session.session_id, "t3",
        "jump / continue must target the live terminal"
    );
    assert_eq!(
        session.turns, 3,
        "turns are the conversation's, not a sum of duplicates"
    );
    assert_eq!(session.last_prompt.as_deref(), Some("最后一句"));
    assert_eq!(session.range.to, None);
    assert_eq!(session.ended_at, None);
}

#[test]
fn all_restarts_dead_still_one_row_pointing_at_the_latest() {
    let (svc, env) = service();
    agent_with_resume(&env, "a", Some("conv-2"));
    let task = svc.note_prompt("a", Some("第一件事")).unwrap().unwrap();
    env.status("a", SessionStatus::Exited);
    agent_with_resume(&env, "b", Some("conv-2"));
    svc.note_prompt("b", Some("接着做")).unwrap();
    env.status("b", SessionStatus::Exited);

    let thread = svc.get_thread(&task).unwrap().unwrap();
    assert_eq!(thread.sessions.len(), 1);
    assert!(!thread.sessions[0].alive);
    assert_eq!(thread.sessions[0].session_id, "b");
}

#[test]
fn different_conversations_and_unknown_resume_ids_stay_separate() {
    let (svc, env) = service();
    agent_with_resume(&env, "x", Some("conv-x"));
    let task = svc.note_prompt("x", Some("同一个任务")).unwrap().unwrap();
    agent_with_resume(&env, "y", Some("conv-y"));
    svc.note_prompt("y", Some("继续")).unwrap();
    agent_with_resume(&env, "z", None);
    svc.note_prompt("z", Some("继续")).unwrap();

    let threads = svc.list_threads(&all()).unwrap();
    let total: usize = threads.iter().map(|thread| thread.sessions.len()).sum();
    assert_eq!(total, 3, "only the same resume id merges");
    let _ = task;
}

/// 后台任务完成通知、压缩前言这种系统注入的「prompt」不该出现在「你：」和脉络里。
#[test]
fn system_injected_prompts_are_not_shown_as_user_words() {
    let (svc, env) = service();
    agent_with_resume(&env, "n", Some("conv-n"));
    let task = svc.note_prompt("n", Some("修一下登录")).unwrap().unwrap();
    svc.note_prompt(
        "n",
        Some("<task-notification>\n<task-id>abc</task-id>\n<status>completed</status>\n</task-notification>"),
    )
    .unwrap();

    let thread = svc.get_thread(&task).unwrap().unwrap();
    assert_eq!(thread.title, "修一下登录");
    assert!(thread.sessions[0].last_prompt.is_none());
    assert!(
        thread
            .timeline
            .iter()
            .all(|entry| !entry.text.contains("task-notification")),
        "{:?}",
        thread.timeline
    );
}
