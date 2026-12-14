use super::digest::{
    closing_question, fallback_fields, first_sentence, last_assistant_in_lines, last_question,
    truncate_chars,
};
use super::state::{is_error_exit, LiveSessionStatus};
use super::*;
use crate::models::workbench::{
    CreateWorkbenchTaskRequest, ListWorkbenchTasksQuery, NeedsYouKind, UpdateWorkbenchTaskRequest,
    WorkbenchLifecycle, WorkbenchSessionRole, WorkbenchState, TASK_THREAD_SCHEMA,
};
use crate::repository::Database;
use crate::services::terminal_service::SessionStatus;
use chrono::{Duration, TimeZone, Utc};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct FakeEnv {
    contexts: Mutex<HashMap<String, SessionContext>>,
    live: Mutex<HashMap<String, LiveSessionStatus>>,
}

impl FakeEnv {
    fn agent(&self, session: &str, cli: &str, project: &str) {
        self.contexts.lock().unwrap().insert(
            session.to_string(),
            SessionContext {
                cli_tool: cli.to_string(),
                project_path: project.to_string(),
                workspace_name: Some("ws".to_string()),
                ..Default::default()
            },
        );
    }

    fn with_binding(&self, session: &str, binding: BindingContext) {
        let mut map = self.contexts.lock().unwrap();
        let entry = map.get_mut(session).expect("context first");
        entry.binding = Some(binding);
    }

    fn status(&self, session: &str, status: SessionStatus) {
        self.status_full(session, status, None, None);
    }

    fn status_full(
        &self,
        session: &str,
        status: SessionStatus,
        exit_code: Option<i32>,
        tool: Option<&str>,
    ) {
        self.live.lock().unwrap().insert(
            session.to_string(),
            LiveSessionStatus {
                status,
                exit_code,
                updated_at_ms: 1_700_000_000_000,
                tool_name: tool.map(str::to_string),
            },
        );
    }
}

impl WorkbenchEnvironment for FakeEnv {
    fn session_context(&self, session_id: &str) -> Option<SessionContext> {
        self.contexts.lock().unwrap().get(session_id).cloned()
    }

    fn live_statuses(&self) -> HashMap<String, LiveSessionStatus> {
        self.live.lock().unwrap().clone()
    }
}

fn service() -> (WorkbenchService, Arc<FakeEnv>) {
    let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
    let env = Arc::new(FakeEnv::default());
    let svc = WorkbenchService::new(WorkbenchRepository::new(db), env.clone());
    (svc, env)
}

fn all() -> ListWorkbenchTasksQuery {
    ListWorkbenchTasksQuery {
        include_archived: true,
        ..Default::default()
    }
}

fn thread_of(svc: &WorkbenchService, session: &str) -> TaskThread {
    let id = svc.task_id_of_session(session).unwrap().expect("task");
    svc.get_thread(&id).unwrap().expect("thread")
}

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
