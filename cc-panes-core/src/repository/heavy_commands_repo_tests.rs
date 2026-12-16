use super::*;

fn setup() -> HeavyCommandsRepository {
    let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
    HeavyCommandsRepository::new(db)
}

fn context() -> HeavySessionContext {
    HeavySessionContext {
        project_path: "D:/repo".into(),
        workspace: Some("ws".into()),
        cli_tool: "claude".into(),
        runtime_kind: "local".into(),
    }
}

fn hook_row(session: &str, cmd: &str, started_at: i64) -> NewHeavyCommand {
    NewHeavyCommand {
        session_id: session.into(),
        context: context(),
        cmd_normalized: cmd.into(),
        cmd_redacted: cmd.into(),
        source: HeavyCommandSource::Hook,
        started_at,
    }
}

fn episode(session: &str, started_at: i64, ended_at: i64) -> HeavyEpisode {
    HeavyEpisode {
        session_id: session.into(),
        context: context(),
        cmd_normalized: "rustc".into(),
        cmd_redacted: "rustc --crate-name x".into(),
        started_at,
        ended_at,
        peak_cpu_pct: 480.0,
        peak_mem_bytes: 3 * 1024 * 1024 * 1024,
        cpu_seconds: 120.5,
    }
}

#[test]
fn insert_then_finish_sets_duration_and_exit_code() {
    let repo = setup();
    let id = repo.insert(&hook_row("s1", "cargo build", 1_000)).unwrap();
    assert!(repo.finish(id, 31_000, Some(0)).unwrap());

    let rows = repo.list(&HeavyCommandQuery::default()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].duration_ms, Some(30_000));
    assert_eq!(rows[0].exit_code, Some(0));
    assert_eq!(rows[0].source, HeavyCommandSource::Hook);
    assert_eq!(rows[0].project_path, "D:/repo");
    assert_eq!(rows[0].target, "local");
}

#[test]
fn mark_target_updates_latest_matching_row_only() {
    let repo = setup();
    let older = repo.insert(&hook_row("s1", "cargo build", 1_000)).unwrap();
    let newer = repo.insert(&hook_row("s1", "cargo build", 2_000)).unwrap();
    assert!(repo
        .mark_target(
            "s1",
            "cargo build",
            "local",
            Some("gate: forced after timeout")
        )
        .unwrap());
    assert!(!repo
        .mark_target("s9", "cargo build", "local", None)
        .unwrap());

    let rows = repo.list(&HeavyCommandQuery::default()).unwrap();
    let find = |id: i64| rows.iter().find(|row| row.id == id).unwrap();
    assert_eq!(
        find(newer).offloaded_reason.as_deref(),
        Some("gate: forced after timeout")
    );
    assert_eq!(find(older).offloaded_reason, None);
}

#[test]
fn finish_on_pruned_row_reports_false() {
    let repo = setup();
    assert!(!repo.finish(999, 1, None).unwrap());
}

#[test]
fn merge_episode_overlapping_hook_row_becomes_both_and_keeps_hook_command() {
    let repo = setup();
    let id = repo.insert(&hook_row("s1", "cargo build", 1_000)).unwrap();
    // 还没 ToolAfter：ended_at NULL 视为"到现在"，episode 落在其中。
    let merged = repo.merge_episode(&episode("s1", 5_000, 20_000)).unwrap();
    assert_eq!(merged, id);

    let rows = repo.list(&HeavyCommandQuery::default()).unwrap();
    assert_eq!(rows.len(), 1, "must merge, not insert a second row");
    assert_eq!(rows[0].source, HeavyCommandSource::Both);
    assert_eq!(rows[0].cmd_normalized, "cargo build");
    assert_eq!(rows[0].peak_cpu_pct, Some(480.0));
    assert_eq!(rows[0].peak_mem_bytes, Some(3 * 1024 * 1024 * 1024));
    assert_eq!(rows[0].cpu_seconds, Some(120.5));

    // 第二段 episode：峰值取大、cpu_seconds 累加。
    let mut second = episode("s1", 21_000, 30_000);
    second.peak_cpu_pct = 100.0;
    second.cpu_seconds = 10.0;
    repo.merge_episode(&second).unwrap();
    let rows = repo.list(&HeavyCommandQuery::default()).unwrap();
    assert_eq!(rows[0].peak_cpu_pct, Some(480.0));
    assert_eq!(rows[0].cpu_seconds, Some(130.5));
}

#[test]
fn merge_episode_without_overlap_inserts_sampler_row() {
    let repo = setup();
    let id = repo.insert(&hook_row("s1", "cargo build", 1_000)).unwrap();
    repo.finish(id, 2_000, Some(0)).unwrap();
    // 另一个会话 / 不重叠的时间窗
    repo.merge_episode(&episode("s2", 5_000, 20_000)).unwrap();
    repo.merge_episode(&episode("s1", 50_000, 60_000)).unwrap();

    let rows = repo.list(&HeavyCommandQuery::default()).unwrap();
    assert_eq!(rows.len(), 3);
    let sampler_rows = rows
        .iter()
        .filter(|row| row.source == HeavyCommandSource::Sampler)
        .count();
    assert_eq!(sampler_rows, 2);
    let s2 = rows.iter().find(|row| row.session_id == "s2").unwrap();
    assert_eq!(s2.cmd_normalized, "rustc");
    assert_eq!(s2.duration_ms, Some(15_000));
}

#[test]
fn list_filters_by_project_and_since_and_limit() {
    let repo = setup();
    repo.insert(&hook_row("s1", "cargo build", 1_000)).unwrap();
    let mut other = hook_row("s2", "npm run build", 2_000);
    other.context.project_path = "E:/other".into();
    repo.insert(&other).unwrap();
    repo.insert(&hook_row("s1", "cargo test", 3_000)).unwrap();

    let by_project = repo
        .list(&HeavyCommandQuery {
            project_path: Some("D:/repo".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_project.len(), 2);

    let since = repo
        .list(&HeavyCommandQuery {
            since: Some(2_000),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(since.len(), 2);

    let limited = repo
        .list(&HeavyCommandQuery {
            limit: Some(1),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].cmd_normalized, "cargo test", "newest first");
}

#[test]
fn aggregate_groups_by_normalized_command_with_percentiles() {
    let repo = setup();
    for (i, duration) in [10_000, 20_000, 30_000, 40_000, 100_000].iter().enumerate() {
        let started = 1_000 + i as i64 * 1_000_000;
        let id = repo
            .insert(&hook_row("s1", "cargo build", started))
            .unwrap();
        repo.finish(id, started + duration, Some(0)).unwrap();
    }
    repo.merge_episode(&episode("s9", 5, 6)).unwrap(); // rustc, 120.5 cpu-s
                                                       // 一条未封账行：计 runs，不计分位
    repo.insert(&hook_row("s1", "cargo build", 9_000_000))
        .unwrap();

    let aggregates = repo.aggregate(None, None).unwrap();
    assert_eq!(aggregates.len(), 2);
    // cpu_seconds 最高的排前面
    assert_eq!(aggregates[0].cmd_normalized, "rustc");
    assert_eq!(aggregates[0].total_cpu_seconds, 120.5);
    let build = &aggregates[1];
    assert_eq!(build.cmd_normalized, "cargo build");
    assert_eq!(build.runs, 6);
    assert_eq!(build.p50_duration_ms, Some(30_000));
    assert_eq!(build.p95_duration_ms, Some(40_000));
    assert_eq!(build.last_started_at, 9_000_000);

    let filtered = repo.aggregate(Some(4_000_000), None).unwrap();
    let build = filtered
        .iter()
        .find(|a| a.cmd_normalized == "cargo build")
        .unwrap();
    assert_eq!(build.runs, 2);
}

#[test]
fn prune_removes_old_closed_and_stale_open_rows() {
    let repo = setup();
    let now = 100 * 24 * 60 * 60 * 1000;
    let old = repo
        .insert(&hook_row("s1", "cargo build", now - RETENTION_MS - 1))
        .unwrap();
    repo.finish(old, now - RETENTION_MS, Some(0)).unwrap();
    repo.insert(&hook_row("s1", "cargo test", now - OPEN_ROW_TTL_MS - 1))
        .unwrap();
    let recent_open = repo.insert(&hook_row("s1", "rg", now - 1_000)).unwrap();
    let recent_closed = repo
        .insert(&hook_row("s1", "git status", now - 5_000))
        .unwrap();
    repo.finish(recent_closed, now - 4_000, Some(0)).unwrap();

    assert_eq!(repo.prune(now).unwrap(), 2);
    let rows = repo.list(&HeavyCommandQuery::default()).unwrap();
    let ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
    assert!(ids.contains(&recent_open));
    assert!(ids.contains(&recent_closed));
    assert_eq!(rows.len(), 2);
}

#[test]
fn clear_all_empties_table() {
    let repo = setup();
    repo.insert(&hook_row("s1", "cargo build", 1)).unwrap();
    repo.insert(&hook_row("s1", "cargo test", 2)).unwrap();
    assert_eq!(repo.clear_all().unwrap(), 2);
    assert!(repo.list(&HeavyCommandQuery::default()).unwrap().is_empty());
}

#[test]
fn session_context_reads_terminal_sessions_table() {
    let repo = setup();
    assert!(repo.session_context("nope").unwrap().is_none());
    repo.db
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO terminal_sessions
                    (session_id, tab_id, pane_id, project_path, workspace_name, cli_tool,
                     runtime_kind, created_at, saved_at)
                 VALUES ('s1', 't', 'p', 'D:/repo', 'ws', 'codex', 'wsl', 'now', 'now')",
            [],
        )
        .unwrap();
    let context = repo.session_context("s1").unwrap().unwrap();
    assert_eq!(
        context,
        HeavySessionContext {
            project_path: "D:/repo".into(),
            workspace: Some("ws".into()),
            cli_tool: "codex".into(),
            runtime_kind: "wsl".into(),
        }
    );
}
