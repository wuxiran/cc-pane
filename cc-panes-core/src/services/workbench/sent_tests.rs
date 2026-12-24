use super::sent::SENT_ECHO_WINDOW_SECONDS;
use super::test_support::{service, thread_of};
use chrono::{Duration, Utc};

fn user_texts(thread: &crate::models::workbench::TaskThread) -> Vec<String> {
    thread
        .timeline
        .iter()
        .filter(|entry| entry.by == "user")
        .map(|entry| entry.text.clone())
        .collect()
}

#[test]
fn a_sent_prompt_shows_up_right_away_and_the_hook_echo_is_not_doubled() {
    let (svc, env) = service();
    env.agent("s1", "codex", "/repo/a");
    let now = Utc::now();
    let task = svc
        .note_prompt_at("s1", Some("看看为什么慢"), now)
        .unwrap()
        .unwrap();

    assert!(svc
        .note_sent_prompt_at(
            &task,
            Some("s1"),
            "  出个表格  ",
            now + Duration::seconds(5)
        )
        .unwrap());
    assert_eq!(
        user_texts(&thread_of(&svc, "s1")),
        ["看看为什么慢", "出个表格"]
    );

    // CLI 收下后 hook 回报同一句：不再记第二条，但轮数照算。
    svc.note_prompt_at("s1", Some("出个表格"), now + Duration::seconds(30))
        .unwrap();
    let thread = thread_of(&svc, "s1");
    assert_eq!(user_texts(&thread), ["看看为什么慢", "出个表格"]);
    assert_eq!(thread.sessions[0].turns, 2);
}

#[test]
fn the_same_words_later_on_are_a_new_step() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let now = Utc::now();
    let task = svc
        .note_prompt_at("s1", Some("开始"), now)
        .unwrap()
        .unwrap();
    svc.note_sent_prompt_at(&task, Some("s1"), "继续", now)
        .unwrap();
    let later = now + Duration::seconds(SENT_ECHO_WINDOW_SECONDS + 1);
    svc.note_prompt_at("s1", Some("继续"), later).unwrap();
    assert_eq!(user_texts(&thread_of(&svc, "s1")), ["开始", "继续", "继续"]);
}

#[test]
fn blank_text_and_unknown_tasks_are_not_recorded() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let task = svc.note_prompt("s1", Some("开始")).unwrap().unwrap();
    assert!(!svc.note_sent_prompt(&task, None, "   ").unwrap());
    assert!(svc.note_sent_prompt("no-such-task", None, "hi").is_err());
    assert_eq!(user_texts(&thread_of(&svc, "s1")), ["开始"]);
}

#[test]
fn delayed_prompt_does_not_reopen_a_later_completion() {
    use crate::models::workbench::{UpdateWorkbenchTaskRequest, WorkbenchLifecycle};
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let before = Utc::now() - Duration::seconds(1);
    let task = svc
        .note_prompt_at("s1", Some("开始"), before)
        .unwrap()
        .unwrap();
    svc.update_task(
        &task,
        UpdateWorkbenchTaskRequest {
            lifecycle: Some(WorkbenchLifecycle::Done),
            ..Default::default()
        },
    )
    .unwrap();
    svc.note_prompt_at("s1", Some("已提交的要求"), before)
        .unwrap();
    let thread = thread_of(&svc, "s1");
    assert_eq!(thread.lifecycle, WorkbenchLifecycle::Done);
    assert!(thread.done_at.is_some());
    svc.note_prompt_at("s1", Some("新的要求"), Utc::now())
        .unwrap();
    assert_eq!(thread_of(&svc, "s1").lifecycle, WorkbenchLifecycle::Active);
}
