use super::{desktop_moves_past_window, follower, on_both};
use crate::models::workbench::{
    WorkbenchDigest, WorkbenchEvent, WorkbenchLifecycle, WorkbenchSessionRole, WorkbenchTask,
    WorkbenchTaskSession,
};
use crate::repository::WorkbenchRepository;

fn task(id: &str) -> WorkbenchTask {
    WorkbenchTask {
        id: id.to_string(),
        title: format!("Task {id}"),
        title_locked: false,
        title_placeholder: false,
        goal: Some("goal".to_string()),
        project_path: "/proj".to_string(),
        workspace_name: Some("ws".to_string()),
        lifecycle: WorkbenchLifecycle::Active,
        snooze_until: None,
        todo_id: None,
        parent_id: None,
        follows_id: None,
        split: None,
        origin: "user".to_string(),
        pending_cli: None,
        created_at: format!("2026-06-01T00:00:0{}Z", id.len()),
        updated_at: "2026-06-01T00:00:00Z".to_string(),
        last_touched_at: "2026-06-01T00:00:00Z".to_string(),
        done_at: None,
    }
}

fn segment(task_id: &str, session_id: &str, range_from: i64) -> WorkbenchTaskSession {
    WorkbenchTaskSession {
        task_id: task_id.to_string(),
        session_id: session_id.to_string(),
        cli_tool: "claude".to_string(),
        role: WorkbenchSessionRole::Main,
        binding_id: None,
        resume_id: None,
        transcript_path: None,
        joined_at: format!("2026-06-01T00:00:{range_from:02}Z"),
        ended_at: None,
        exit_code: None,
        last_seen_at: None,
        last_turn_end_at: None,
        needs_since: None,
        range_from,
        range_to: None,
        turns: 1,
        first_prompt: Some("hi".to_string()),
        last_prompt: Some("hi".to_string()),
    }
}

fn event(task_id: &str, text: &str) -> WorkbenchEvent {
    WorkbenchEvent {
        id: 0,
        task_id: task_id.to_string(),
        at: "2026-06-01T00:00:00Z".to_string(),
        kind: "step".to_string(),
        text: text.to_string(),
        by: "user".to_string(),
        code: None,
        session_id: None,
    }
}

fn digest(task_id: &str) -> WorkbenchDigest {
    WorkbenchDigest {
        task_id: task_id.to_string(),
        session_id: String::new(),
        source: "fallback".to_string(),
        goal: Some("goal".to_string()),
        done: None,
        stopped_at: None,
        needs_you: None,
        next_step: None,
        suggest_done: false,
        generated_at: "2026-06-01T00:00:00Z".to_string(),
        input_cursor: "turn:1".to_string(),
    }
}

#[test]
fn workbench_repository_matrix() {
    on_both(|side| {
        let repo = WorkbenchRepository::new(side.db.clone());
        repo.upsert_task(&task("a")).unwrap();
        repo.upsert_task(&task("bb")).unwrap();
        let mut archived = task("ccc");
        archived.lifecycle = WorkbenchLifecycle::Archived;
        archived.follows_id = Some("a".to_string());
        repo.upsert_task(&archived).unwrap();
        let mut child = task("dddd");
        child.parent_id = Some("a".to_string());
        repo.upsert_task(&child).unwrap();

        assert_eq!(
            repo.get_task("a").unwrap().unwrap().title,
            "Task a",
            "{}",
            side.label
        );
        assert!(repo.get_task("missing").unwrap().is_none());
        assert_eq!(repo.list_tasks(true).unwrap().len(), 4, "{}", side.label);
        assert_eq!(repo.list_tasks(false).unwrap().len(), 3, "{}", side.label);

        repo.upsert_session(&segment("a", "s1", 0)).unwrap();
        let mut closed = segment("a", "s1", 0);
        closed.range_to = Some(3);
        repo.upsert_session(&closed).unwrap();
        repo.upsert_session(&segment("a", "s1", 3)).unwrap();
        repo.upsert_session(&segment("a", "s2", 0)).unwrap();
        assert_eq!(
            repo.current_segment("s1").unwrap().unwrap().range_from,
            3,
            "{}",
            side.label
        );
        assert_eq!(repo.latest_segment("s1").unwrap().unwrap().range_from, 3);
        assert!(repo.current_segment("nope").unwrap().is_none());
        assert_eq!(repo.list_sessions().unwrap().len(), 3, "{}", side.label);
        assert_eq!(repo.sessions_of_task("a").unwrap().len(), 3);
        assert_eq!(repo.set_last_seen("s1", "2026-06-02T00:00:00Z").unwrap(), 2);
        repo.delete_segment("a", "s2", 0).unwrap();
        assert_eq!(
            repo.sessions_of_task("a").unwrap().len(),
            2,
            "{}",
            side.label
        );
        assert_eq!(repo.move_sessions("a", "bb").unwrap(), 2, "{}", side.label);
        assert!(repo.sessions_of_task("a").unwrap().is_empty());

        repo.add_event(&event("a", "one")).unwrap();
        repo.add_event(&event("a", "two")).unwrap();
        let events = repo.list_events().unwrap();
        assert_eq!(events.len(), 2, "{}", side.label);
        assert_eq!(events[1].text, "two");
        repo.move_events("a", "bb").unwrap();
        assert!(repo
            .list_events()
            .unwrap()
            .iter()
            .all(|e| e.task_id == "bb"));

        repo.upsert_digest(&digest("bb")).unwrap();
        let mut newer = digest("bb");
        newer.done = Some("done".to_string());
        repo.upsert_digest(&newer).unwrap();
        let digests = repo.list_digests().unwrap();
        assert_eq!(digests.len(), 1, "{}", side.label);
        assert_eq!(digests[0].done.as_deref(), Some("done"));
        repo.delete_digests_of_task("bb").unwrap();
        assert!(repo.list_digests().unwrap().is_empty(), "{}", side.label);

        // The transactional delete: children gone, references detached.
        repo.upsert_digest(&digest("a")).unwrap();
        repo.add_event(&event("a", "three")).unwrap();
        repo.upsert_session(&segment("a", "s9", 0)).unwrap();
        assert!(repo.delete_task("a").unwrap(), "{}", side.label);
        assert!(!repo.delete_task("a").unwrap());
        assert!(repo.sessions_of_task("a").unwrap().is_empty());
        assert!(repo.list_events().unwrap().iter().all(|e| e.task_id != "a"));
        assert!(repo.list_digests().unwrap().is_empty());
        assert_eq!(repo.get_task("dddd").unwrap().unwrap().parent_id, None);
        assert_eq!(repo.get_task("ccc").unwrap().unwrap().follows_id, None);

        let on_disk = WorkbenchRepository::new(side.desktop.clone());
        assert!(on_disk.get_task("a").unwrap().is_none(), "{}", side.label);
        assert_eq!(
            on_disk.sessions_of_task("bb").unwrap().len(),
            2,
            "{}",
            side.label
        );
    });
}

#[test]
fn workbench_follower_delete_outside_window_writes_nothing() {
    let side = follower();
    let repo = WorkbenchRepository::new(side.db.clone());
    repo.upsert_task(&task("a")).unwrap();
    repo.add_event(&event("a", "one")).unwrap();
    desktop_moves_past_window(&side);
    let error = repo.delete_task("a").unwrap_err().to_string();
    assert!(error.contains("DB_SCHEMA_OUT_OF_WINDOW"), "{error}");
    let on_disk = WorkbenchRepository::new(side.desktop.clone());
    assert!(on_disk.get_task("a").unwrap().is_some());
    assert_eq!(on_disk.list_events().unwrap().len(), 1);
}
