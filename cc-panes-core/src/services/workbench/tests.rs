use super::digest::{
    closing_question, fallback_fields, first_sentence, last_assistant_in_lines, last_question,
    truncate_chars,
};
use super::state::is_error_exit;
use super::*;
use crate::models::workbench::{
    CreateWorkbenchTaskRequest, ListWorkbenchTasksQuery, NeedsYouKind, UpdateWorkbenchTaskRequest,
    WorkbenchLifecycle, WorkbenchSessionRole, WorkbenchState, TASK_THREAD_SCHEMA,
};
use crate::services::terminal_service::SessionStatus;
use chrono::{Duration, TimeZone, Utc};

use super::test_support::{all, service, thread_of};

// ============ 自动建任务 ============

#[test]
fn first_prompt_creates_task_titled_from_prompt() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let task = svc
        .note_prompt("s1", Some("修复登录页在 Safari 下的白屏问题\n详细说明……"))
        .unwrap()
        .expect("task created");
    let thread = svc.get_thread(&task).unwrap().unwrap();
    assert_eq!(thread.schema, TASK_THREAD_SCHEMA);
    assert_eq!(thread.title, "修复登录页在 Safari 下的白屏问题");
    assert_eq!(thread.project.path, "/repo/a");
    assert_eq!(thread.project.workspace.as_deref(), Some("ws"));
    assert_eq!(thread.origin, "auto");
    assert_eq!(thread.sessions.len(), 1);
    assert_eq!(thread.sessions[0].range.from, "turn:0");
    assert_eq!(thread.sessions[0].range.to, None);
    assert_eq!(thread.timeline[0].kind, "goal");
    assert_eq!(thread.timeline[0].by, "user");
}

#[test]
fn title_is_truncated_to_forty_chars() {
    let long = "一".repeat(60);
    let title = title_from_prompt(&long).unwrap();
    assert_eq!(title.chars().count(), AUTO_TITLE_CHARS);
    assert!(title.ends_with('…'));
}

#[test]
fn shell_sessions_do_not_create_tasks() {
    let (svc, _env) = service();
    // FakeEnv 不认识的会话 = 普通 shell
    assert_eq!(svc.note_prompt("shell-1", Some("ls")).unwrap(), None);
    assert!(svc.list_threads(&all()).unwrap().is_empty());
    assert!(!super::is_agent_cli("none"));
    assert!(super::is_agent_cli("claude"));
}

#[test]
fn later_prompts_stay_in_the_same_task_and_count_turns() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let first = svc.note_prompt("s1", Some("first")).unwrap();
    let second = svc.note_prompt("s1", Some("second")).unwrap();
    assert_eq!(first, second);
    let thread = thread_of(&svc, "s1");
    assert_eq!(thread.sessions[0].turns, 2);
    assert_eq!(thread.sessions[0].last_prompt.as_deref(), Some("second"));
    assert_eq!(thread.timeline.len(), 2);
    assert_eq!(thread.timeline[1].kind, "step");
}

#[test]
fn placeholder_title_is_replaced_by_first_real_prompt() {
    let (svc, env) = service();
    env.agent("s1", "codex", "/repo/proj");
    svc.note_prompt("s1", None).unwrap();
    assert_eq!(thread_of(&svc, "s1").title, "codex · proj");
    svc.note_prompt("s1", Some("真正的任务")).unwrap();
    assert_eq!(thread_of(&svc, "s1").title, "真正的任务");
}

// ============ 编排归队 ============

#[test]
fn worker_joins_leader_task_as_worker() {
    let (svc, env) = service();
    env.agent("leader", "claude", "/repo/a");
    env.with_binding(
        "leader",
        BindingContext {
            id: "b-leader".into(),
            title: "重构编排".into(),
            is_worker: false,
            parent_binding_id: None,
            parent_session_id: None,
            todo_id: None,
        },
    );
    let leader_task = svc.note_prompt("leader", Some("plan")).unwrap().unwrap();
    assert_eq!(thread_of(&svc, "leader").title, "重构编排");

    env.agent("w1", "codex", "/repo/a-wt");
    env.with_binding(
        "w1",
        BindingContext {
            id: "b-w1".into(),
            title: "worker 1".into(),
            is_worker: true,
            parent_binding_id: Some("b-leader".into()),
            parent_session_id: Some("leader".into()),
            todo_id: None,
        },
    );
    let worker_task = svc.note_prompt("w1", Some("do part 1")).unwrap().unwrap();
    assert_eq!(worker_task, leader_task);
    let thread = svc.get_thread(&leader_task).unwrap().unwrap();
    let worker = thread
        .sessions
        .iter()
        .find(|s| s.session_id == "w1")
        .unwrap();
    assert_eq!(worker.role, WorkbenchSessionRole::Worker);
    assert_eq!(worker.binding_id.as_deref(), Some("b-w1"));
}

#[test]
fn resumed_session_returns_to_original_task() {
    let (svc, env) = service();
    env.agent("old", "claude", "/repo/a");
    env.contexts
        .lock()
        .unwrap()
        .get_mut("old")
        .unwrap()
        .resume_id = Some("r-1".into());
    let original = svc.note_prompt("old", Some("first")).unwrap().unwrap();
    svc.note_transition("old", SessionStatus::Idle, SessionStatus::Exited)
        .unwrap();

    env.agent("new", "claude", "/repo/a");
    env.contexts
        .lock()
        .unwrap()
        .get_mut("new")
        .unwrap()
        .resume_id = Some("r-1".into());
    let resumed = svc.note_prompt("new", Some("continue")).unwrap().unwrap();
    assert_eq!(resumed, original);
}

#[test]
fn manual_task_is_claimed_by_next_matching_session() {
    let (svc, env) = service();
    let created = svc
        .create_task(CreateWorkbenchTaskRequest {
            title: "补文档".into(),
            project_path: "/repo/a".into(),
            pending_cli: Some("claude".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(created.pending_cli.as_deref(), Some("claude"));
    // 不同 CLI 不认领
    env.agent("x", "codex", "/repo/a");
    let other = svc.note_prompt("x", Some("unrelated")).unwrap().unwrap();
    assert_ne!(other, created.id);
    // 同项目同 CLI 认领
    env.agent("s1", "claude", "/repo/a");
    let claimed = svc.note_prompt("s1", Some("写第 3 章")).unwrap().unwrap();
    assert_eq!(claimed, created.id);
    let thread = svc.get_thread(&created.id).unwrap().unwrap();
    assert_eq!(thread.title, "补文档", "manual title is locked");
    assert_eq!(thread.pending_cli, None);
}

#[test]
fn unstarted_task_can_be_rearmed_for_claim_after_window_expires() {
    let (svc, env) = service();
    let created = svc
        .create_task(CreateWorkbenchTaskRequest {
            title: "整理发版清单".into(),
            project_path: "/repo/a".into(),
            pending_cli: Some("claude".into()),
            ..Default::default()
        })
        .unwrap();
    let later = Utc::now() + Duration::minutes(CLAIM_WINDOW_MINUTES + 20);
    // 窗口过了：新会话不认领，自己建卡
    env.agent("late", "claude", "/repo/a");
    let other = svc
        .note_prompt_at("late", Some("别的事"), later)
        .unwrap()
        .unwrap();
    assert_ne!(other, created.id);
    // 「继续」重开认领窗口，下一个同项目同 CLI 的会话认领这张卡
    svc.update_task(
        &created.id,
        UpdateWorkbenchTaskRequest {
            pending_cli: Some("claude".into()),
            ..Default::default()
        },
    )
    .unwrap();
    env.agent("s2", "claude", "/repo/a");
    let claimed = svc
        .note_prompt_at("s2", Some("开始吧"), Utc::now() + Duration::minutes(1))
        .unwrap()
        .unwrap();
    assert_eq!(claimed, created.id);
    // 已有会话的任务不再接受认领
    let thread = svc
        .update_task(
            &created.id,
            UpdateWorkbenchTaskRequest {
                pending_cli: Some("codex".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(thread.pending_cli, None);
}

// ============ /clear 切段 ============

#[test]
fn clear_splits_session_into_follow_up_task() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let first = svc.note_prompt("s1", Some("写第一章")).unwrap().unwrap();
    svc.note_prompt("s1", Some("再改改")).unwrap();
    assert!(svc.note_session_cleared("s1").unwrap());
    // /clear 后还没 prompt：会话暂时不属于任何任务
    assert_eq!(svc.task_id_of_session("s1").unwrap(), None);
    let second = svc
        .note_prompt("s1", Some("写定时任务章节"))
        .unwrap()
        .unwrap();
    assert_ne!(first, second);

    let old = svc.get_thread(&first).unwrap().unwrap();
    assert_eq!(old.sessions[0].range.from, "turn:0");
    assert_eq!(old.sessions[0].range.to.as_deref(), Some("turn:2"));
    assert!(!old.sessions[0].alive);
    assert_eq!(old.relations.followed_by.as_deref(), Some(second.as_str()));

    let new = svc.get_thread(&second).unwrap().unwrap();
    assert_eq!(new.relations.follows.as_deref(), Some(first.as_str()));
    let split = new.relations.split.expect("split");
    assert_eq!(split.how, "system");
    assert_eq!(split.at, "turn:2");
    assert_eq!(new.sessions[0].range.from, "turn:2");
    assert_eq!(new.title, "写定时任务章节");
}

#[test]
fn clear_without_prompt_does_not_split() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    svc.note_prompt("s1", Some("a")).unwrap();
    assert!(svc.note_session_cleared("s1").unwrap());
    assert!(
        !svc.note_session_cleared("s1").unwrap(),
        "nothing to close twice"
    );
}

#[test]
fn merge_back_rejoins_split_segments() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let first = svc.note_prompt("s1", Some("一")).unwrap().unwrap();
    svc.note_prompt("s1", Some("二")).unwrap();
    svc.note_session_cleared("s1").unwrap();
    let second = svc.note_prompt("s1", Some("三")).unwrap().unwrap();

    let merged = svc.merge_tasks(&second, &first).unwrap();
    assert_eq!(merged.id, first);
    assert_eq!(merged.sessions.len(), 1, "adjacent segments joined");
    assert_eq!(merged.sessions[0].range.to, None);
    assert_eq!(merged.sessions[0].turns, 3);
    assert!(svc.get_thread(&second).unwrap().is_none());
    assert_eq!(
        svc.task_id_of_session("s1").unwrap().as_deref(),
        Some(first.as_str())
    );
    assert_eq!(merged.relations.followed_by, None);
}

// ============ 状态推导 ============

#[test]
fn running_waiting_error_and_review_states() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    svc.note_prompt("s1", Some("go")).unwrap();

    env.status("s1", SessionStatus::Thinking);
    assert_eq!(thread_of(&svc, "s1").state, WorkbenchState::Running);

    env.status("s1", SessionStatus::WaitingInput);
    svc.note_transition("s1", SessionStatus::Thinking, SessionStatus::WaitingInput)
        .unwrap();
    let waiting = thread_of(&svc, "s1");
    assert_eq!(waiting.state, WorkbenchState::NeedsYou);
    assert_eq!(
        waiting.needs_you.as_ref().unwrap().kind,
        NeedsYouKind::Reply
    );
    assert_eq!(
        waiting.needs_you.as_ref().unwrap().session_id.as_deref(),
        Some("s1")
    );

    env.status_full("s1", SessionStatus::WaitingInput, None, Some("Bash"));
    assert_eq!(
        thread_of(&svc, "s1").needs_you.unwrap().kind,
        NeedsYouKind::Permission
    );

    env.status("s1", SessionStatus::Error);
    assert_eq!(
        thread_of(&svc, "s1").needs_you.unwrap().kind,
        NeedsYouKind::Error
    );

    // 一轮跑完、还没看过 → 待验收；看过即清
    env.status("s1", SessionStatus::Idle);
    svc.note_transition("s1", SessionStatus::Thinking, SessionStatus::Idle)
        .unwrap();
    let review = thread_of(&svc, "s1");
    assert_eq!(review.needs_you.unwrap().kind, NeedsYouKind::Review);
    assert!(svc.mark_seen("s1").unwrap());
    assert_eq!(thread_of(&svc, "s1").state, WorkbenchState::Parked);
    assert!(!svc.mark_seen("s1").unwrap(), "second focus is a no-op");
}

/// app 重启后旧会话没了、同一段对话由新会话续上：旧会话那轮「没看过」不能一直挂着。
#[test]
fn review_of_a_dead_session_is_dropped_once_its_conversation_is_resumed() {
    use super::state::{derive_own_state, SessionView};
    let (svc, env) = service();
    env.agent("old", "claude", "/repo/a");
    let id = svc.note_prompt("old", Some("算账")).unwrap().unwrap();
    env.status("old", SessionStatus::Idle);
    svc.note_transition("old", SessionStatus::Thinking, SessionStatus::Idle)
        .unwrap();
    let task = svc.repo.get_task(&id).unwrap().unwrap();
    let mut old = svc.repo.current_segment("old").unwrap().unwrap();
    old.resume_id = Some("conv".into());
    old.joined_at = "2026-12-16T04:00:00.000Z".into();
    let mut resumed = old.clone();
    resumed.session_id = "new".into();
    resumed.joined_at = "2026-12-16T07:00:00.000Z".into();
    resumed.last_turn_end_at = None;
    let idle = env.live_statuses()["old"].clone();

    let state_of = |old_live, resumed: &crate::models::workbench::WorkbenchTaskSession| {
        let views = [
            SessionView {
                row: &old,
                live: old_live,
            },
            SessionView {
                row: resumed,
                live: Some(&idle),
            },
        ];
        derive_own_state(&task, &views, "", Utc::now()).state
    };
    assert_eq!(state_of(None, &resumed), WorkbenchState::Parked);
    // 旧会话还活着：照常提醒
    assert_eq!(state_of(Some(&idle), &resumed), WorkbenchState::NeedsYou);
    // 不是同一段对话、但旧会话已经不在了：窗格没了，也不再拿「待验收」拉人
    let mut other = resumed.clone();
    other.resume_id = Some("another".into());
    assert_eq!(state_of(None, &other), WorkbenchState::Parked);
}

/// 关掉的会话（标签关了 / kill / 重启后没恢复）不再挂着「需要你 · 待验收」。
#[test]
fn closed_session_does_not_keep_asking_for_review() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    svc.note_prompt("s1", Some("做个官网")).unwrap();
    env.status("s1", SessionStatus::Idle);
    svc.note_transition("s1", SessionStatus::Thinking, SessionStatus::Idle)
        .unwrap();
    assert_eq!(thread_of(&svc, "s1").state, WorkbenchState::NeedsYou);
    env.remove_status("s1");
    assert_eq!(thread_of(&svc, "s1").state, WorkbenchState::Parked);
}

/// 刚 resume 的会话停在输入框，PTY 弱判据报「等输入」（回放的回复以问号结尾）：不是在等你。
#[test]
fn waiting_input_without_a_busy_turn_is_not_needs_you() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    svc.note_prompt("s1", Some("迁移到东方通有风险吗")).unwrap();
    env.status("s1", SessionStatus::WaitingInput);
    svc.note_transition(
        "s1",
        SessionStatus::Initializing,
        SessionStatus::WaitingInput,
    )
    .unwrap();
    assert_eq!(thread_of(&svc, "s1").state, WorkbenchState::Parked);
    // 一轮跑到一半停下来等人：照常亮
    svc.note_transition("s1", SessionStatus::Thinking, SessionStatus::WaitingInput)
        .unwrap();
    assert_eq!(thread_of(&svc, "s1").state, WorkbenchState::NeedsYou);
}

/// 画面弱判据报的「等输入」（回放的回复以问号结尾、TUI 底栏 `>`）：即使是从忙进入的也不拉人。
#[test]
fn weak_pty_waiting_is_not_needs_you() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    svc.note_prompt("s1", Some("a")).unwrap();
    env.status_from(
        "s1",
        SessionStatus::WaitingInput,
        crate::services::terminal_service::StatusSource::PtyWeak,
    );
    svc.note_transition("s1", SessionStatus::Thinking, SessionStatus::WaitingInput)
        .unwrap();
    assert_eq!(thread_of(&svc, "s1").state, WorkbenchState::Parked);
}

/// CLI 自报（hook）或画面强判据的「等输入」：权威，不看是从哪儿进来的。
#[test]
fn hook_or_strong_pty_waiting_is_needs_you() {
    use crate::services::terminal_service::StatusSource;
    for source in [StatusSource::Hook, StatusSource::Pty] {
        let (svc, env) = service();
        env.agent("s1", "claude", "/repo/a");
        svc.note_prompt("s1", Some("a")).unwrap();
        env.status_from("s1", SessionStatus::WaitingInput, source);
        assert_eq!(
            thread_of(&svc, "s1").state,
            WorkbenchState::NeedsYou,
            "{source:?}"
        );
    }
}

/// 等授权（带工具名）不看是从哪儿进来的，总是算。
#[test]
fn permission_wait_counts_even_without_transition() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    svc.note_prompt("s1", Some("a")).unwrap();
    env.status_full("s1", SessionStatus::WaitingInput, None, Some("Bash"));
    assert_eq!(thread_of(&svc, "s1").state, WorkbenchState::NeedsYou);
}

/// resume 续上的会话挂回已归档的卡：卡回到工作台上。
#[test]
fn resumed_session_reactivates_archived_task() {
    let (svc, env) = service();
    env.agent("old", "claude", "/repo/a");
    env.with_resume("old", "conv");
    let id = svc.note_prompt("old", Some("做吧")).unwrap().unwrap();
    let mut task = svc.repo.get_task(&id).unwrap().unwrap();
    task.lifecycle = crate::models::workbench::WorkbenchLifecycle::Archived;
    svc.repo.upsert_task(&task).unwrap();
    env.remove_status("old");

    env.agent("new", "claude", "/repo/a");
    env.with_resume("new", "conv");
    env.history(
        "new",
        SessionHistory {
            first_prompt: Some("做吧".into()),
            last_prompt: Some("做吧".into()),
            user_turns: 59,
        },
    );
    env.status("new", SessionStatus::Idle);
    assert_eq!(svc.reconcile_live().unwrap(), vec![id.clone()]);
    let task = svc.repo.get_task(&id).unwrap().unwrap();
    assert_eq!(
        task.lifecycle,
        crate::models::workbench::WorkbenchLifecycle::Active
    );
}

#[test]
fn worker_turn_end_does_not_ask_for_review() {
    let (svc, env) = service();
    env.agent("w", "codex", "/repo/a");
    env.with_binding(
        "w",
        BindingContext {
            id: "b".into(),
            title: "w".into(),
            is_worker: true,
            parent_binding_id: None,
            parent_session_id: None,
            todo_id: None,
        },
    );
    svc.note_prompt("w", Some("x")).unwrap();
    env.status("w", SessionStatus::Idle);
    svc.note_transition("w", SessionStatus::Thinking, SessionStatus::Idle)
        .unwrap();
    assert_eq!(thread_of(&svc, "w").state, WorkbenchState::Parked);
}

#[test]
fn nonzero_exit_is_error_but_signal_exit_is_not() {
    assert!(is_error_exit(Some(1)));
    assert!(!is_error_exit(Some(0)));
    assert!(!is_error_exit(Some(-1)));
    assert!(!is_error_exit(Some(137)));
    assert!(!is_error_exit(None));

    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    svc.note_prompt("s1", Some("a")).unwrap();
    svc.note_prompt("s1", Some("b")).unwrap();
    env.status_full("s1", SessionStatus::Exited, Some(2), None);
    svc.note_transition("s1", SessionStatus::Idle, SessionStatus::Exited)
        .unwrap();
    let thread = thread_of_closed(&svc);
    assert_eq!(thread.needs_you.unwrap().kind, NeedsYouKind::Error);
}

fn thread_of_closed(svc: &WorkbenchService) -> TaskThread {
    svc.list_threads(&all())
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
}

#[test]
fn short_session_exit_is_archived_as_noise() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let id = svc.note_prompt("s1", Some("hi")).unwrap().unwrap();
    env.status_full("s1", SessionStatus::Exited, Some(0), None);
    svc.note_transition("s1", SessionStatus::Idle, SessionStatus::Exited)
        .unwrap();
    let thread = svc.get_thread(&id).unwrap().unwrap();
    assert_eq!(thread.state, WorkbenchState::Archived);
    assert!(svc
        .list_threads(&ListWorkbenchTasksQuery::default())
        .unwrap()
        .is_empty());
}

#[test]
fn longer_session_exit_is_kept() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let id = svc.note_prompt("s1", Some("a")).unwrap().unwrap();
    svc.note_prompt("s1", Some("b")).unwrap();
    env.status_full("s1", SessionStatus::Exited, Some(0), None);
    svc.note_transition("s1", SessionStatus::Idle, SessionStatus::Exited)
        .unwrap();
    let thread = svc.get_thread(&id).unwrap().unwrap();
    assert_ne!(thread.state, WorkbenchState::Archived);
    assert!(!thread.sessions[0].alive);
}

#[test]
fn snoozed_task_is_parked_even_when_waiting() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let id = svc.note_prompt("s1", Some("a")).unwrap().unwrap();
    env.status("s1", SessionStatus::WaitingInput);
    let until = (Utc::now() + Duration::hours(2)).to_rfc3339();
    svc.update_task(
        &id,
        UpdateWorkbenchTaskRequest {
            snooze_until: Some(Some(until)),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        svc.get_thread(&id).unwrap().unwrap().state,
        WorkbenchState::Parked
    );
}

#[test]
fn idle_session_with_closing_question_needs_reply() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let id = svc.note_prompt("s1", Some("帮我选方案")).unwrap().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.jsonl");
    std::fs::write(
        &path,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"两种方案都可以。你想用 A 还是 B？"}]}}"#,
    )
    .unwrap();
    svc.note_transcript_path("s1", path.to_str().unwrap())
        .unwrap();
    env.status("s1", SessionStatus::Idle);
    assert!(svc.refresh_digest("s1", true).unwrap());
    // 看过了也仍然是「等回复」：问题还没回答
    svc.note_transition("s1", SessionStatus::Thinking, SessionStatus::Idle)
        .unwrap();
    svc.mark_seen("s1").unwrap();
    let thread = svc.get_thread(&id).unwrap().unwrap();
    let need = thread.needs_you.expect("needs you");
    assert_eq!(need.kind, NeedsYouKind::Reply);
    assert_eq!(need.question, "你想用 A 还是 B？");
    let digest = thread.digest.expect("digest");
    assert_eq!(digest.source, "fallback");
    assert_eq!(digest.stopped_at.as_deref(), Some("两种方案都可以。"));
    assert_eq!(thread.goal.as_deref(), Some("帮我选方案"));
}

// ============ 父子 ============

#[test]
fn parent_child_two_levels_and_aggregation() {
    let (svc, env) = service();
    let parent = svc
        .create_task(CreateWorkbenchTaskRequest {
            title: "发版".into(),
            project_path: "/repo/a".into(),
            ..Default::default()
        })
        .unwrap();
    let child = svc
        .create_task(CreateWorkbenchTaskRequest {
            title: "写 changelog".into(),
            project_path: "/repo/a".into(),
            parent: Some(parent.id.clone()),
            ..Default::default()
        })
        .unwrap();
    // 第三层被拒
    let grandchild = svc.create_task(CreateWorkbenchTaskRequest {
        title: "x".into(),
        project_path: "/repo/a".into(),
        parent: Some(child.id.clone()),
        ..Default::default()
    });
    assert!(grandchild.is_err());
    // 有子任务的不能变成子任务
    let other = svc
        .create_task(CreateWorkbenchTaskRequest {
            title: "y".into(),
            project_path: "/repo/a".into(),
            ..Default::default()
        })
        .unwrap();
    let demote = svc.update_task(
        &parent.id,
        UpdateWorkbenchTaskRequest {
            parent: Some(Some(other.id.clone())),
            ..Default::default()
        },
    );
    assert!(demote.is_err());

    // 子任务等你 → 父任务也亮
    env.agent("c1", "claude", "/repo/a");
    svc.attach_session(&child.id, "c1").unwrap();
    env.status("c1", SessionStatus::WaitingInput);
    svc.note_transition("c1", SessionStatus::Thinking, SessionStatus::WaitingInput)
        .unwrap();
    let lifted = svc.get_thread(&parent.id).unwrap().unwrap();
    assert_eq!(lifted.state, WorkbenchState::NeedsYou);
    assert_eq!(
        lifted.needs_you.unwrap().from_child.as_deref(),
        Some(child.id.as_str())
    );
    assert_eq!(lifted.relations.children, vec![child.id.clone()]);

    // 子任务全部完成 → suggestDone
    svc.update_task(
        &child.id,
        UpdateWorkbenchTaskRequest {
            lifecycle: Some(WorkbenchLifecycle::Done),
            ..Default::default()
        },
    )
    .unwrap();
    let parent_thread = svc.get_thread(&parent.id).unwrap().unwrap();
    assert!(parent_thread.suggest_done);
    assert_eq!(parent_thread.state, WorkbenchState::Parked);
    let summary = parent_thread.child_summary.unwrap();
    assert_eq!((summary.total, summary.done), (1, 1));
}

#[test]
fn attach_moves_current_segment_between_tasks() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let auto = svc.note_prompt("s1", Some("a")).unwrap().unwrap();
    let target = svc
        .create_task(CreateWorkbenchTaskRequest {
            title: "目标".into(),
            project_path: "/repo/a".into(),
            ..Default::default()
        })
        .unwrap();
    svc.attach_session(&target.id, "s1").unwrap();
    assert_eq!(
        svc.task_id_of_session("s1").unwrap().as_deref(),
        Some(target.id.as_str())
    );
    let old = svc.get_thread(&auto).unwrap().unwrap();
    assert_eq!(old.sessions[0].range.to.as_deref(), Some("turn:1"));
}

#[test]
fn done_and_reopen_record_timeline() {
    let (svc, _env) = service();
    let task = svc
        .create_task(CreateWorkbenchTaskRequest {
            title: "t".into(),
            project_path: "/repo/a".into(),
            ..Default::default()
        })
        .unwrap();
    let done = svc
        .update_task(
            &task.id,
            UpdateWorkbenchTaskRequest {
                lifecycle: Some(WorkbenchLifecycle::Done),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(done.state, WorkbenchState::Done);
    assert!(done.done_at.is_some());
    assert_eq!(done.timeline.last().unwrap().kind, "done");
    let renamed = svc
        .update_task(
            &task.id,
            UpdateWorkbenchTaskRequest {
                title: Some("  新标题 ".into()),
                lifecycle: Some(WorkbenchLifecycle::Active),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(renamed.title, "新标题");
    assert_eq!(renamed.locks, vec!["title".to_string()]);
    assert!(renamed.done_at.is_none());
    assert!(svc.delete_task(&task.id).unwrap());
    assert!(svc.get_thread(&task.id).unwrap().is_none());
}

fn mark_done(svc: &WorkbenchService, id: &str) {
    svc.update_task(
        id,
        UpdateWorkbenchTaskRequest {
            lifecycle: Some(WorkbenchLifecycle::Done),
            ..Default::default()
        },
    )
    .unwrap();
}

#[test]
fn a_new_request_reopens_a_done_task() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let id = svc.note_prompt("s1", Some("做个官网")).unwrap().unwrap();

    mark_done(&svc, &id);
    svc.note_prompt("s1", Some("再加个联系页")).unwrap();
    env.status("s1", SessionStatus::Thinking);
    let thread = thread_of(&svc, "s1");
    assert_eq!(thread.state, WorkbenchState::Running);
    assert!(thread.done_at.is_none());

    // 从任务面板发的话也算，不等 CLI 回报。
    mark_done(&svc, &id);
    svc.note_sent_prompt(&id, Some("s1"), "改下配色").unwrap();
    let thread = thread_of(&svc, "s1");
    assert_eq!(thread.lifecycle, WorkbenchLifecycle::Active);
    assert!(thread.done_at.is_none());
}

#[test]
fn automatic_messages_leave_a_done_task_done() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    let id = svc.note_prompt("s1", Some("做个官网")).unwrap().unwrap();
    mark_done(&svc, &id);
    for prompt in [
        "<task-notification>build finished</task-notification>",
        "[worker-report] id=b status=completed summary=ok",
        "[worker-alert] id=b title=w",
    ] {
        svc.note_prompt("s1", Some(prompt)).unwrap();
        let thread = thread_of(&svc, "s1");
        assert_eq!(thread.state, WorkbenchState::Done, "{prompt}");
        assert!(thread.done_at.is_some());
    }
}

#[test]
fn empty_title_is_rejected() {
    let (svc, _env) = service();
    let result = svc.create_task(CreateWorkbenchTaskRequest {
        title: "   ".into(),
        project_path: "/repo/a".into(),
        ..Default::default()
    });
    assert!(result.is_err());
}

#[test]
fn list_filters_by_workspace_and_state() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    svc.note_prompt("s1", Some("a")).unwrap();
    env.status("s1", SessionStatus::Thinking);
    let running = svc
        .list_threads(&ListWorkbenchTasksQuery {
            states: Some(vec![WorkbenchState::Running]),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(running.len(), 1);
    let other_ws = svc
        .list_threads(&ListWorkbenchTasksQuery {
            workspace: Some("nope".into()),
            ..Default::default()
        })
        .unwrap();
    assert!(other_ws.is_empty());
}

#[test]
fn thread_serializes_with_contract_field_names() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    svc.note_prompt("s1", Some("a")).unwrap();
    env.status("s1", SessionStatus::WaitingInput);
    svc.note_transition("s1", SessionStatus::Thinking, SessionStatus::WaitingInput)
        .unwrap();
    let json = serde_json::to_value(thread_of(&svc, "s1")).unwrap();
    assert_eq!(json["schema"], "ccpanes.task-thread/1");
    assert_eq!(json["state"], "needs_you");
    assert_eq!(json["needsYou"]["kind"], "reply");
    assert_eq!(json["sessions"][0]["range"]["from"], "turn:0");
    assert_eq!(json["sessions"][0]["status"], "waitingInput");
    assert!(json["relations"]["followedBy"].is_null());
    assert!(json["schedules"].as_array().unwrap().is_empty());
}

// ============ fallback 摘要 ============

#[test]
fn digest_sentence_helpers() {
    assert_eq!(
        first_sentence("改好了 a.rs 的逻辑。接着跑测试。"),
        Some("改好了 a.rs 的逻辑。".into())
    );
    assert_eq!(first_sentence("## 结论\n- 已完成"), Some("结论".into()));
    assert_eq!(
        last_question("先这样。要继续吗？好的"),
        Some("要继续吗？".into())
    );
    assert_eq!(closing_question("要继续吗？好的"), None);
    assert_eq!(
        closing_question("做完了。要提交吗?"),
        Some("要提交吗?".into())
    );
    assert_eq!(truncate_chars("abcdef", 4), "abc…");
    let fields = fallback_fields(Some("  目标  "), Some("停在这里。要我继续吗？"), false);
    assert_eq!(fields.goal.as_deref(), Some("目标"));
    assert_eq!(fields.stopped_at.as_deref(), Some("停在这里。"));
    assert_eq!(fields.needs_you.as_deref(), Some("要我继续吗？"));
}

#[test]
fn digest_skips_code_fences() {
    let text = "```rust\nfn main() {}\n```\n已经修好了。";
    assert_eq!(first_sentence(text), Some("已经修好了。".into()));
}

#[test]
fn last_assistant_reads_claude_and_codex_lines() {
    let claude = [
        r#"{"type":"user","message":{"role":"user","content":"hi"}}"#,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"答复一"}]}}"#,
        r#"{"type":"user","message":{"role":"user","content":"again"}}"#,
    ];
    assert_eq!(
        last_assistant_in_lines("claude", &claude).as_deref(),
        Some("答复一")
    );
    let codex = [
        r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"codex 回复"}]}}"#,
    ];
    assert_eq!(
        last_assistant_in_lines("codex", &codex).as_deref(),
        Some("codex 回复")
    );
    assert_eq!(last_assistant_in_lines("claude", &["not json"]), None);
}

#[test]
fn digest_debounce_skips_second_refresh() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    svc.note_prompt("s1", Some("a")).unwrap();
    assert!(svc.refresh_digest("s1", false).unwrap());
    assert!(!svc.refresh_digest("s1", false).unwrap());
    assert!(svc.refresh_digest("s1", true).unwrap());
    let thread = thread_of(&svc, "s1");
    // 没有会话记录时，停在哪退回到最后一条 prompt
    assert_eq!(thread.progress.now.as_deref(), Some("a"));
}

/// 一轮刚结束又来一轮（或会话记录刚落盘）：输入变了，防抖不能吞掉这次刷新。
#[test]
fn digest_debounce_does_not_swallow_changed_input() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    svc.note_prompt("s1", Some("a")).unwrap();
    assert!(svc.refresh_digest("s1", false).unwrap());
    svc.note_prompt("s1", Some("b")).unwrap();
    assert!(svc.refresh_digest("s1", false).unwrap());
    assert_eq!(thread_of(&svc, "s1").progress.now.as_deref(), Some("b"));
}

#[test]
fn timeline_is_capped_to_contract_limit() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    for index in 0..25 {
        svc.note_prompt("s1", Some(&format!("p{index}"))).unwrap();
    }
    let thread = thread_of(&svc, "s1");
    assert_eq!(thread.timeline.len(), thread::TIMELINE_LIMIT);
    assert!(thread.earlier.is_some());
    assert_eq!(thread.timeline.last().unwrap().text, "p24");
}

#[test]
fn needs_since_uses_transition_time() {
    let (svc, env) = service();
    env.agent("s1", "claude", "/repo/a");
    svc.note_prompt("s1", Some("a")).unwrap();
    let at = Utc.with_ymd_and_hms(2026, 12, 13, 8, 0, 0).unwrap();
    svc.note_transition_at(
        "s1",
        SessionStatus::Thinking,
        SessionStatus::WaitingInput,
        at,
    )
    .unwrap();
    env.status("s1", SessionStatus::WaitingInput);
    let since = thread_of(&svc, "s1").needs_you.unwrap().since;
    assert!(since.starts_with("2026-12-13T08:00:00"));
}
