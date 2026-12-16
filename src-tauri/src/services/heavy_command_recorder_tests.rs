use super::*;
use cc_cli_adapters::ToolMatcher;
use cc_panes_core::models::HeavyCommandQuery;
use cc_panes_core::repository::Database;
use serde_json::json;

fn before() -> CcPaneEvent {
    CcPaneEvent::ToolBefore(ToolMatcher::default())
}

fn after() -> CcPaneEvent {
    CcPaneEvent::ToolAfter(ToolMatcher::default())
}

#[test]
fn parse_bash_hook_only_accepts_bash_tool_events() {
    let payload = json!({
        "tool_name": "Bash",
        "tool_use_id": "toolu_1",
        "tool_input": { "command": "cargo build --release" }
    });
    let sample = parse_bash_hook(&before(), &payload).expect("bash before");
    assert_eq!(sample.tool_use_id.as_deref(), Some("toolu_1"));
    assert_eq!(sample.command.as_deref(), Some("cargo build --release"));
    assert!(!sample.is_after);

    let other_tool = json!({ "tool_name": "Read", "tool_input": { "command": "x" } });
    assert!(parse_bash_hook(&before(), &other_tool).is_none());

    let other_event = parse_bash_hook(&CcPaneEvent::TurnEnd, &payload);
    assert!(other_event.is_none());

    let empty = json!({ "tool_name": "Bash", "tool_input": { "command": "  " } });
    assert!(parse_bash_hook(&before(), &empty).is_none());
}

#[test]
fn parse_bash_hook_after_extracts_exit_code_and_ignores_interrupted() {
    let ok = json!({
        "tool_name": "Bash",
        "tool_use_id": "toolu_1",
        "tool_response": { "stdout": "", "exit_code": 3 }
    });
    let sample = parse_bash_hook(&after(), &ok).expect("bash after");
    assert!(sample.is_after);
    assert_eq!(sample.exit_code, Some(3));
    assert!(sample.command.is_none());

    let interrupted = json!({
        "tool_name": "Bash",
        "tool_response": { "interrupted": true, "exit_code": 130 }
    });
    assert_eq!(
        parse_bash_hook(&after(), &interrupted).unwrap().exit_code,
        None
    );

    let no_code = json!({ "tool_name": "Bash", "tool_response": { "stdout": "ok" } });
    assert_eq!(parse_bash_hook(&after(), &no_code).unwrap().exit_code, None);
}

fn worker() -> (Worker, Arc<HeavyCommandsRepository>, Arc<Database>) {
    let db = Arc::new(Database::new_fallback().expect("db"));
    let repo = Arc::new(HeavyCommandsRepository::new(db.clone()));
    (Worker::new(repo.clone()), repo, db)
}

#[test]
fn worker_pairs_before_and_after_by_tool_use_id() {
    let (mut worker, repo, _db) = worker();
    worker.handle(Message::Before {
        session_id: "s1".into(),
        tool_use_id: Some("a".into()),
        cmd_normalized: "cargo build".into(),
        cmd_redacted: "cargo build --release".into(),
        at: 1_000,
    });
    worker.handle(Message::Before {
        session_id: "s1".into(),
        tool_use_id: Some("b".into()),
        cmd_normalized: "rg".into(),
        cmd_redacted: "rg foo".into(),
        at: 2_000,
    });
    assert_eq!(worker.pending_len(), 2);
    // 乱序 After：b 先结束
    worker.handle(Message::After {
        session_id: "s1".into(),
        tool_use_id: Some("b".into()),
        exit_code: Some(1),
        at: 2_500,
    });
    worker.handle(Message::After {
        session_id: "s1".into(),
        tool_use_id: Some("a".into()),
        exit_code: Some(0),
        at: 31_000,
    });
    assert_eq!(worker.pending_len(), 0);

    let rows = repo.list(&HeavyCommandQuery::default()).unwrap();
    let build = rows
        .iter()
        .find(|r| r.cmd_normalized == "cargo build")
        .unwrap();
    assert_eq!(build.duration_ms, Some(30_000));
    assert_eq!(build.exit_code, Some(0));
    let rg = rows.iter().find(|r| r.cmd_normalized == "rg").unwrap();
    assert_eq!(rg.duration_ms, Some(500));
    assert_eq!(rg.exit_code, Some(1));
}

#[test]
fn worker_without_tool_use_id_pairs_fifo_per_session_and_ignores_unmatched_after() {
    let (mut worker, repo, _db) = worker();
    for at in [1_000, 2_000] {
        worker.handle(Message::Before {
            session_id: "codex".into(),
            tool_use_id: None,
            cmd_normalized: "cargo test".into(),
            cmd_redacted: "cargo test".into(),
            at,
        });
    }
    worker.handle(Message::After {
        session_id: "codex".into(),
        tool_use_id: None,
        exit_code: Some(0),
        at: 5_000,
    });
    // 无匹配起始行的 After 必须被安静忽略（app 重启后的半截调用）
    worker.handle(Message::After {
        session_id: "unknown".into(),
        tool_use_id: Some("zzz".into()),
        exit_code: Some(0),
        at: 5_000,
    });
    let rows = repo.list(&HeavyCommandQuery::default()).unwrap();
    assert_eq!(rows.len(), 2);
    let first = rows.iter().find(|r| r.started_at == 1_000).unwrap();
    assert_eq!(
        first.duration_ms,
        Some(4_000),
        "FIFO: oldest start closes first"
    );
    let second = rows.iter().find(|r| r.started_at == 2_000).unwrap();
    assert_eq!(second.duration_ms, None);
    assert_eq!(worker.pending_len(), 1);
}

/// 审查 #9：ToolAfter 永远不来的起始行要在 Prune 时逐出（24 h），键数封顶。
#[test]
fn prune_evicts_stale_pending_starts_and_caps_key_count() {
    let (mut worker, _repo, _db) = worker();
    let before = |session: &str, id: &str, at: i64| Message::Before {
        session_id: session.into(),
        tool_use_id: Some(id.into()),
        cmd_normalized: "cargo build".into(),
        cmd_redacted: "cargo build".into(),
        at,
    };
    let now = 10 * PENDING_MAX_AGE_MS;
    worker.handle(before("s1", "old", now - PENDING_MAX_AGE_MS - 1));
    worker.handle(before("s1", "fresh", now - 1_000));
    worker.handle(before("s2", "fresh-2", now));
    assert_eq!(
        worker.pending_len(),
        2,
        "insertion already enforces retention"
    );

    assert_eq!(worker.evict_stale_pending(now), 0);
    assert_eq!(worker.pending_len(), 2, "only the 24 h old start goes");
    // 逐出后 After 匹配不上就被安静忽略；新鲜的仍可配对
    worker.handle(Message::After {
        session_id: "s1".into(),
        tool_use_id: Some("old".into()),
        exit_code: Some(0),
        at: now,
    });
    worker.handle(Message::After {
        session_id: "s1".into(),
        tool_use_id: Some("fresh".into()),
        exit_code: Some(0),
        at: now,
    });
    assert_eq!(worker.pending_len(), 1);

    // 键数封顶：超过 MAX_PENDING_KEYS 时最早的键先走
    for i in 0..(MAX_PENDING_KEYS + 5) {
        worker.handle(before("flood", &format!("t{i}"), now + i as i64));
    }
    assert_eq!(
        worker.pending_len(),
        MAX_PENDING_KEYS,
        "cap is enforced on every insertion"
    );
    assert_eq!(worker.evict_stale_pending(now + 10), 0);
    assert_eq!(worker.pending_len(), MAX_PENDING_KEYS);
    // 最老的（s2/fresh-2 at=now 与 flood/t0..）先走，最新的 flood/t1028 还在
    worker.handle(Message::After {
        session_id: "flood".into(),
        tool_use_id: Some(format!("t{}", MAX_PENDING_KEYS + 4)),
        exit_code: Some(0),
        at: now + 100,
    });
    assert_eq!(worker.pending_len(), MAX_PENDING_KEYS - 1);

    // 走 Prune 消息也会逐出（真实时钟：1970 年的起始行一定过期）
    worker.handle(before("ancient", "x", 1_000));
    worker.handle(Message::Prune);
    assert!(worker.pending_len() < MAX_PENDING_KEYS);
}

#[test]
fn worker_fills_episode_context_from_terminal_sessions() {
    let (mut worker, repo, db) = worker();
    db.connection()
        .unwrap()
        .execute_batch(
            "INSERT INTO terminal_sessions
                    (session_id, tab_id, pane_id, project_path, workspace_name, cli_tool,
                     runtime_kind, created_at, saved_at)
                 VALUES ('s1', 't', 'p', 'D:/repo', 'ws', 'claude', 'local', 'now', 'now');",
        )
        .unwrap();
    worker.handle(Message::Episode(HeavyEpisode {
        session_id: "s1".into(),
        context: HeavySessionContext::default(),
        cmd_normalized: "rustc".into(),
        cmd_redacted: "rustc".into(),
        started_at: 1,
        ended_at: 10_000,
        peak_cpu_pct: 300.0,
        peak_mem_bytes: 1,
        cpu_seconds: 9.0,
    }));
    let rows = repo.list(&HeavyCommandQuery::default()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].project_path, "D:/repo");
    assert_eq!(rows[0].workspace.as_deref(), Some("ws"));
    assert_eq!(rows[0].source, HeavyCommandSource::Sampler);
}
#[test]
fn pruning_deadline_survives_continuous_messages() {
    let start = Instant::now();
    let interval = Duration::from_secs(60);
    let mut deadline = start + interval;
    let mut prunes = 0;
    for second in 1..=180 {
        // Each iteration represents a message, with no idle interval.
        if prune_due(&mut deadline, start + Duration::from_secs(second), interval) {
            prunes += 1;
        }
    }
    assert_eq!(prunes, 3);
}
