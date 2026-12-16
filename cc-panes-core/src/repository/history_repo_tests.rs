use super::*;

fn repo() -> HistoryRepository {
    let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
    HistoryRepository::new(db)
}

#[test]
fn add_with_pty_session_round_trip_via_find_by_launch_id() {
    // Critical regression test: covers the MCP `launch_task` path that
    // synchronously inserts a row keyed by `project_id = child_launch_id`
    // with `pty_session_id` already filled. A grandchild call must then
    // be able to look up its caller via `find_by_launch_id` and pull the
    // pty_session_id back out for `parent_session_id` propagation.
    let r = repo();
    let launch_id = "orch-child-1";
    let pty_session = "pty-session-abc";

    let id = r
        .add_with_pty_session(
            launch_id,
            "my-project",
            "/tmp/my-project",
            pty_session,
            "claude",
            "local",
            None,
            None,
            None,
            Some("/tmp/my-project"),
            None,
            None,
            None, // model_id
            None,
            None,
            None,
        )
        .expect("insert");
    assert!(id > 0);

    let found = r
        .find_by_launch_id(launch_id)
        .expect("find ok")
        .expect("row exists");

    assert_eq!(found.project_id, launch_id);
    assert_eq!(found.pty_session_id.as_deref(), Some(pty_session));
    assert_eq!(found.cli_tool, "claude");
    assert_eq!(found.runtime_kind, "local");
    // resume_session_id is filled later by `update_session_started`.
    assert!(found.resume_session_id.is_none());
}

#[test]
fn clear_identity_is_pty_and_old_resume_compare_and_set() {
    let r = repo();
    let id = r
        .add_with_pty_session(
            "clear-launch",
            "project",
            "/tmp/project",
            "pty-clear",
            "claude",
            "local",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    r.update_session_started(
        "clear-launch",
        "pty-clear",
        "resume-old",
        "claude",
        "local",
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        r.clear_session_identity_by_pty_if_matches("pty-clear", "stale")
            .unwrap(),
        None
    );
    assert_eq!(
        r.find_by_launch_id("clear-launch")
            .unwrap()
            .unwrap()
            .resume_session_id
            .as_deref(),
        Some("resume-old")
    );
    // A new SessionStart wins the race; the delayed clear for the old id is a no-op.
    r.update_session_started(
        "clear-launch",
        "pty-clear",
        "resume-new",
        "claude",
        "local",
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        r.clear_session_identity_by_pty_if_matches("pty-clear", "resume-old")
            .unwrap(),
        None
    );
    assert_eq!(
        r.find_by_launch_id("clear-launch")
            .unwrap()
            .unwrap()
            .resume_session_id
            .as_deref(),
        Some("resume-new")
    );
    assert_eq!(
        r.clear_session_identity_by_pty_if_matches("pty-clear", "resume-new")
            .unwrap(),
        Some(id)
    );
    let cleared = r.find_by_launch_id("clear-launch").unwrap().unwrap();
    assert!(cleared.resume_session_id.is_none());
}

#[test]
fn clear_does_not_match_legacy_field_when_authoritative_resume_is_new() {
    let r = repo();
    r.add_with_pty_session(
        "legacy-clear",
        "project",
        "/tmp/project",
        "pty-legacy",
        "claude",
        "local",
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap();
    r.update_session_started(
        "legacy-clear",
        "pty-legacy",
        "resume-new",
        "claude",
        "local",
        None,
        None,
    )
    .unwrap();
    let conn = r.db.connection().unwrap();
    conn.execute("UPDATE launch_history SET claude_session_id = 'resume-old' WHERE project_id = 'legacy-clear'", []).unwrap();
    drop(conn);
    assert_eq!(
        r.clear_session_identity_by_pty_if_matches("pty-legacy", "resume-old")
            .unwrap(),
        None
    );
    assert_eq!(
        r.find_by_launch_id("legacy-clear")
            .unwrap()
            .unwrap()
            .resume_session_id
            .as_deref(),
        Some("resume-new")
    );
}

#[test]
fn clear_tombstone_rejects_old_issued_and_scan_replays_until_new_session_start() {
    let r = repo();
    r.add_with_pty_session(
        "tombstone-clear",
        "project",
        "/tmp/project",
        "pty-tombstone",
        "claude",
        "local",
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap();
    r.update_session_started(
        "tombstone-clear",
        "pty-tombstone",
        "resume-old",
        "claude",
        "local",
        None,
        None,
    )
    .unwrap();
    r.clear_session_identity_by_pty_if_matches("pty-tombstone", "resume-old")
        .unwrap();
    for source in ["issued", "rollout-scan"] {
        let result = r
            .update_resume_session_with_source_by_pty("pty-tombstone", "resume-old", source)
            .unwrap();
        assert_eq!(result.unwrap().resume_session_id, "");
        assert!(r
            .find_by_launch_id("tombstone-clear")
            .unwrap()
            .unwrap()
            .resume_session_id
            .is_none());
    }
    // A valid new SessionStart removes the tombstone and installs its identity.
    r.update_session_started(
        "tombstone-clear",
        "pty-tombstone",
        "resume-new",
        "claude",
        "local",
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        r.find_by_launch_id("tombstone-clear")
            .unwrap()
            .unwrap()
            .resume_session_id
            .as_deref(),
        Some("resume-new")
    );
    for source in ["issued", "rollout-scan"] {
        r.update_resume_session_with_source_by_pty("pty-tombstone", "resume-old", source)
            .unwrap();
        let current = r.find_by_launch_id("tombstone-clear").unwrap().unwrap();
        assert_eq!(current.resume_session_id.as_deref(), Some("resume-new"));
        assert_eq!(current.resume_source.as_deref(), Some("hook"));
    }
}

#[test]
fn add_with_pty_session_preserves_provider_and_model_ids() {
    let r = repo();
    let launch_id = "orch-model-a";

    r.add_with_pty_session(
        launch_id,
        "my-project",
        "/tmp/my-project",
        "pty-model-a",
        "claude",
        "local",
        None,
        None,
        None,
        Some("/tmp/my-project"),
        Some("provider-a"),
        None,
        Some("claude-sonnet-4-5"),
        None,
        None,
        None,
    )
    .expect("insert");

    let found = r
        .find_by_launch_id(launch_id)
        .expect("find ok")
        .expect("row exists");

    assert_eq!(found.provider_id.as_deref(), Some("provider-a"));
    assert_eq!(found.model_id.as_deref(), Some("claude-sonnet-4-5"));
}

#[test]
fn add_round_trip_preserves_provider_and_model_ids() {
    let r = repo();
    let launch_id = "launch-model-a";

    r.add(
        launch_id,
        "my-project",
        "/tmp/my-project",
        "claude",
        "local",
        None,
        None,
        None,
        Some("/tmp/my-project"),
        Some("provider-a"),
        None,
        Some("claude-sonnet-4-5"),
        None,
        None,
        None,
    )
    .expect("insert");

    let found = r
        .find_by_launch_id(launch_id)
        .expect("find ok")
        .expect("row exists");

    assert_eq!(found.provider_id.as_deref(), Some("provider-a"));
    assert_eq!(found.model_id.as_deref(), Some("claude-sonnet-4-5"));
    assert_eq!(found.provider_account_id, None);
}

#[test]
fn provider_account_id_round_trips_through_add_and_add_with_pty_session() {
    let r = repo();
    r.add(
        "launch-account-a",
        "my-project",
        "/tmp/my-project",
        "claude",
        "local",
        None,
        None,
        None,
        None,
        Some("provider-a"),
        Some("work"),
        None,
        None,
        None,
        None,
    )
    .expect("insert");
    r.add_with_pty_session(
        "launch-account-b",
        "my-project",
        "/tmp/my-project",
        "pty-account-b",
        "claude",
        "local",
        None,
        None,
        None,
        None,
        Some("provider-a"),
        Some("personal"),
        None,
        None,
        None,
        None,
    )
    .expect("insert with pty");

    let account = |launch_id: &str| {
        r.find_by_launch_id(launch_id)
            .expect("find ok")
            .expect("row exists")
            .provider_account_id
    };
    assert_eq!(account("launch-account-a").as_deref(), Some("work"));
    assert_eq!(account("launch-account-b").as_deref(), Some("personal"));
    // list 走同一份列清单，也要带出来
    assert!(r
        .list(10)
        .expect("list")
        .iter()
        .any(|record| record.provider_account_id.as_deref() == Some("work")));
}

#[test]
fn rows_written_before_the_account_column_load_with_a_null_account() {
    let db = Arc::new(Database::new_in_memory().expect("db"));
    db.connection()
        .expect("connection")
        .execute(
            "INSERT INTO launch_history (
                    project_id, project_name, project_path, launched_at, provider_id
                 ) VALUES ('legacy-launch', 'Legacy', '/legacy', '2026-01-01T00:00:00Z', 'provider-a')",
            [],
        )
        .expect("seed legacy row");
    let r = HistoryRepository::new(db);

    let found = r
        .find_by_launch_id("legacy-launch")
        .expect("find ok")
        .expect("row exists");
    assert_eq!(found.provider_id.as_deref(), Some("provider-a"));
    assert_eq!(found.provider_account_id, None);
}

#[test]
fn bind_pty_session_records_the_resolved_account_and_keeps_the_requested_one_otherwise() {
    let r = repo();
    for launch_id in ["launch-bind-resolved", "launch-bind-unknown"] {
        r.add(
            launch_id,
            "my-project",
            "/tmp/my-project",
            "claude",
            "local",
            None,
            None,
            None,
            None,
            Some("provider-a"),
            Some("requested"),
            None,
            None,
            None,
            None,
        )
        .expect("insert");
    }

    r.bind_pty_session(
        "launch-bind-resolved",
        "pty-resolved",
        "claude",
        None,
        Some("provider-a"),
        Some("resolved"),
    )
    .expect("bind")
    .expect("matched");
    // 旧 daemon 不报实际账号：保留启动时请求的那个，而不是抹成 NULL
    r.bind_pty_session(
        "launch-bind-unknown",
        "pty-unknown",
        "claude",
        None,
        Some("provider-a"),
        None,
    )
    .expect("bind")
    .expect("matched");

    let account = |launch_id: &str| {
        r.find_by_launch_id(launch_id)
            .expect("find ok")
            .expect("row exists")
            .provider_account_id
    };
    assert_eq!(account("launch-bind-resolved").as_deref(), Some("resolved"));
    assert_eq!(account("launch-bind-unknown").as_deref(), Some("requested"));
}

#[test]
fn add_with_pty_session_then_update_session_started_fills_resume_id() {
    // After hook callback arrives, update_session_started must still
    // succeed against the pre-inserted row (otherwise the cli-hook path
    // would no-op and downstream listings would miss the resume id).
    let r = repo();
    let launch_id = "orch-child-2";
    let pty_session = "pty-xyz";

    r.add_with_pty_session(
        launch_id,
        "proj",
        "/tmp/proj",
        pty_session,
        "claude",
        "local",
        None,
        None,
        None,
        None,
        None,
        None,
        None, // model_id
        None,
        None,
        None,
    )
    .expect("insert");

    let row_id = r
        .update_session_started(
            launch_id,
            pty_session,
            "resume-uuid",
            "claude",
            "local",
            None,
            None,
        )
        .expect("update ok")
        .expect("row matched");
    assert!(row_id > 0);

    let found = r
        .find_by_launch_id(launch_id)
        .expect("find ok")
        .expect("row exists");
    assert_eq!(found.pty_session_id.as_deref(), Some(pty_session));
    assert_eq!(found.resume_session_id.as_deref(), Some("resume-uuid"));
}

fn launch_with_resume(r: &HistoryRepository, launch_id: &str, pty: &str, source: &str) {
    r.add_with_pty_session(
        launch_id,
        "proj",
        "/tmp/proj",
        pty,
        "antigravity",
        "local",
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .expect("insert");
    r.update_resume_session_with_source_by_pty(pty, &format!("{source}-id"), source)
        .expect("seed resume")
        .expect("row matched");
}

fn stored_resume(r: &HistoryRepository, launch_id: &str) -> (Option<String>, Option<String>) {
    let found = r.find_by_launch_id(launch_id).unwrap().unwrap();
    (found.resume_session_id, found.resume_source)
}

/// 审阅 #3：SessionStart hook（35）不能覆盖用户手动指定（40）的 resume id。
#[test]
fn session_started_hook_does_not_replace_a_manual_resume_id() {
    let r = repo();
    launch_with_resume(&r, "launch-manual", "pty-manual", "manual");

    r.update_session_started(
        "launch-manual",
        "pty-manual",
        "hook-id",
        "antigravity",
        "local",
        None,
        Some("/tmp/proj"),
    )
    .expect("update ok")
    .expect("row matched");

    assert_eq!(
        stored_resume(&r, "launch-manual"),
        (Some("manual-id".into()), Some("manual".into()))
    );
    // 元数据照常更新
    let found = r.find_by_launch_id("launch-manual").unwrap().unwrap();
    assert_eq!(found.launch_cwd.as_deref(), Some("/tmp/proj"));
}

/// 被拒时返回落库后的值（orchestrator 的 `history-updated` 广播用它）。
#[test]
fn rejected_session_started_reports_the_stored_identity() {
    let r = repo();
    launch_with_resume(&r, "launch-report", "pty-report", "manual");

    let stored = r
        .update_session_started_with_result(
            "launch-report",
            "pty-report",
            "hook-id",
            "antigravity",
            "local",
            None,
            None,
        )
        .unwrap()
        .unwrap();

    assert_eq!(stored.resume_session_id, "manual-id");
    assert_eq!(stored.resume_source.as_deref(), Some("manual"));

    launch_with_resume(&r, "launch-report-2", "pty-report-2", "rollout-scan");
    let stored = r
        .update_session_started_with_result(
            "launch-report-2",
            "pty-report-2",
            "hook-id",
            "codex",
            "local",
            None,
            None,
        )
        .unwrap()
        .unwrap();
    assert_eq!(stored.resume_session_id, "hook-id");
    assert_eq!(stored.resume_source.as_deref(), Some("hook"));
}

#[test]
fn session_started_hook_replaces_a_backfilled_resume_id() {
    let r = repo();
    launch_with_resume(&r, "launch-backfill", "pty-backfill", "backfill");

    r.update_session_started(
        "launch-backfill",
        "pty-backfill",
        "hook-id",
        "antigravity",
        "local",
        None,
        None,
    )
    .expect("update ok")
    .expect("row matched");

    assert_eq!(
        stored_resume(&r, "launch-backfill"),
        (Some("hook-id".into()), Some("hook".into()))
    );
}

#[test]
fn repeated_session_started_hook_is_idempotent() {
    let r = repo();
    launch_with_resume(&r, "launch-repeat", "pty-repeat", "rescue");
    let first = r
        .update_session_started(
            "launch-repeat",
            "pty-repeat",
            "hook-id",
            "antigravity",
            "local",
            None,
            None,
        )
        .unwrap();
    let second = r
        .update_session_started(
            "launch-repeat",
            "pty-repeat",
            "hook-id",
            "antigravity",
            "local",
            None,
            None,
        )
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(
        stored_resume(&r, "launch-repeat"),
        (Some("hook-id".into()), Some("hook".into()))
    );
}

#[test]
fn upsert_session_started_inserts_when_no_record_exists() {
    // GUI 经 TabBar 新建 WSL Codex 的路径：从未 INSERT 过 launch_history。
    // upsert 必须创建一条带 pty + resume 的记录，否则 reload 永远无法 codex resume。
    let r = repo();
    let launch_id = "gui-codex-1";

    let id = r
        .upsert_session_started(
            launch_id,
            "pty-gui-1",
            "019e893b-resume",
            "codex",
            "wsl",
            Some("Ubuntu"),
            Some("/mnt/i/emergency-enterprise-project"), // launch_cwd
            "/mnt/i/emergency-enterprise-project",       // project_path
            "emergency-enterprise-project",              // project_name
            None,                                        // workspace_path
        )
        .expect("upsert insert");
    assert!(id > 0);

    let found = r
        .find_by_launch_id(launch_id)
        .expect("find ok")
        .expect("row exists");
    assert_eq!(found.project_id, launch_id);
    assert_eq!(found.project_name, "emergency-enterprise-project");
    assert_eq!(found.pty_session_id.as_deref(), Some("pty-gui-1"));
    assert_eq!(found.resume_session_id.as_deref(), Some("019e893b-resume"));
    assert_eq!(found.cli_tool, "codex");
    assert_eq!(found.runtime_kind, "wsl");
}

#[test]
fn upsert_session_started_updates_existing_without_duplicating() {
    // 已有记录（handleOpenTerminal / MCP 路径已 add）：upsert 走 UPDATE 分支，不新增行。
    let r = repo();
    let launch_id = "existing-1";

    r.add_with_pty_session(
        launch_id,
        "proj",
        "/tmp/proj",
        "new-pty",
        "codex",
        "wsl",
        None,
        None,
        None,
        None,
        None,
        None,
        None, // model_id
        None,
        None,
        None,
    )
    .expect("seed insert");

    let id = r
        .upsert_session_started(
            launch_id,
            "new-pty",
            "resume-xyz",
            "codex",
            "wsl",
            None,
            None,
            "/tmp/proj",
            "proj",
            None,
        )
        .expect("upsert update");
    assert!(id > 0);

    let matching: Vec<_> = r
        .list(100)
        .expect("list")
        .into_iter()
        .filter(|rec| rec.project_id == launch_id)
        .collect();
    assert_eq!(
        matching.len(),
        1,
        "upsert must not duplicate an existing record"
    );
    assert_eq!(matching[0].pty_session_id.as_deref(), Some("new-pty"));
    assert_eq!(matching[0].resume_session_id.as_deref(), Some("resume-xyz"));
}

#[test]
fn update_resume_session_with_source_by_pty_round_trip() {
    // OSC 标题捕获路径：按 pty_session_id 写入 resume id + 来源，
    // 且 list/find 各查询的 mapper 必须把 resume_source 带回来。
    let r = repo();
    let launch_id = "osc-capture-1";
    let pty_session = "pty-osc-1";

    r.add_with_pty_session(
        launch_id,
        "proj",
        "/tmp/proj",
        pty_session,
        "codex",
        "local",
        None,
        None,
        None,
        None,
        None,
        None,
        None, // model_id
        None,
        None,
        None,
    )
    .expect("seed insert");

    // 无匹配 pty 时返回 None，不误写
    assert_eq!(
        r.update_resume_session_with_source_by_pty("no-such-pty", "id-x", "osc-title")
            .expect("update ok"),
        None
    );

    let selected = r
        .update_resume_session_with_source_by_pty(
            pty_session,
            "019eb252-b6bf-79f2-abfb-ff801aaaaaaa",
            "osc-title",
        )
        .expect("update ok")
        .expect("row matched");
    assert!(selected.record_id > 0);
    assert_eq!(
        selected.resume_session_id,
        "019eb252-b6bf-79f2-abfb-ff801aaaaaaa"
    );
    assert_eq!(selected.resume_source.as_deref(), Some("osc-title"));

    let found = r
        .find_by_pty_session_id(pty_session)
        .expect("find ok")
        .expect("row exists");
    assert_eq!(
        found.resume_session_id.as_deref(),
        Some("019eb252-b6bf-79f2-abfb-ff801aaaaaaa")
    );
    assert_eq!(found.resume_source.as_deref(), Some("osc-title"));

    // 标题轮换（trust 重建线程）：再次写入应覆盖为最新 id
    r.update_resume_session_with_source_by_pty(
        pty_session,
        "019eb252-ffff-79f2-abfb-ff801bbbbbbb",
        "osc-title",
    )
    .expect("update ok")
    .expect("row matched");
    let found = r
        .find_by_pty_session_id(pty_session)
        .expect("find ok")
        .expect("row exists");
    assert_eq!(
        found.resume_session_id.as_deref(),
        Some("019eb252-ffff-79f2-abfb-ff801bbbbbbb")
    );
}

#[test]
fn update_resume_source_marks_existing_record() {
    let r = repo();
    let id = r
        .add_with_pty_session(
            "issued-1",
            "proj",
            "/tmp/proj",
            "pty-1",
            "claude",
            "local",
            None,
            None,
            None,
            None,
            None,
            None,
            None, // model_id
            None,
            None,
            None,
        )
        .expect("insert");

    r.update_session_id(id, "11111111-2222-3333-4444-555555555555")
        .expect("set resume id");
    r.update_resume_source(id, "issued").expect("set source");

    let found = r
        .find_by_launch_id("issued-1")
        .expect("find ok")
        .expect("row exists");
    assert_eq!(found.resume_source.as_deref(), Some("issued"));
}

// ---- `\\?\` UNC 污染防线（docs/35-unc-path-contamination.md）----

/// 入库防线：`add` 写入的 launch_cwd / workspace_path 读出必须干净。
#[cfg(windows)]
#[test]
fn add_strips_verbatim_prefix_from_paths() {
    let r = repo();
    r.add(
        "launch-unc-1",
        "proj",
        r"C:\proj",
        "claude",
        "local",
        None,
        Some("ws"),
        Some(r"\\?\C:\Users\me\.cc-panes-dev\workspaces\default"),
        Some(r"\\?\C:\proj"),
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .expect("insert");

    let found = r
        .find_by_launch_id("launch-unc-1")
        .expect("find ok")
        .expect("row exists");
    assert_eq!(found.launch_cwd.as_deref(), Some(r"C:\proj"));
    assert_eq!(
        found.workspace_path.as_deref(),
        Some(r"C:\Users\me\.cc-panes-dev\workspaces\default")
    );
}

/// 根因路径：hook 上报的 UNC cwd 经 update_session_started 落库后必须干净。
#[cfg(windows)]
#[test]
fn update_session_started_strips_verbatim_prefix_from_launch_cwd() {
    let r = repo();
    r.add(
        "launch-unc-2",
        "proj",
        r"C:\proj",
        "claude",
        "local",
        None,
        None,
        None,
        Some(r"C:\proj"),
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .expect("insert");

    r.update_session_started(
        "launch-unc-2",
        "pty-1",
        "resume-1",
        "claude",
        "local",
        None,
        Some(r"\\?\C:\proj"),
    )
    .expect("update ok")
    .expect("row matched");

    let found = r
        .find_by_launch_id("launch-unc-2")
        .expect("find ok")
        .expect("row exists");
    assert_eq!(found.launch_cwd.as_deref(), Some(r"C:\proj"));
}

/// upsert 的 INSERT 分支（GUI TabBar 新建路径）同样要过防线。
#[cfg(windows)]
#[test]
fn upsert_session_started_strips_verbatim_prefix_on_insert() {
    let r = repo();
    r.upsert_session_started(
        "launch-unc-3",
        "pty-2",
        "resume-2",
        "claude",
        "local",
        None,
        Some(r"\\?\C:\proj"),
        r"C:\proj",
        "proj",
        Some(r"\\?\C:\ws"),
    )
    .expect("upsert insert");

    let found = r
        .find_by_launch_id("launch-unc-3")
        .expect("find ok")
        .expect("row exists");
    assert_eq!(found.launch_cwd.as_deref(), Some(r"C:\proj"));
    assert_eq!(found.workspace_path.as_deref(), Some(r"C:\ws"));
}

/// 非 Windows 平台必须是 no-op：Unix 下 `\` 是合法文件名字符，不得改写。
#[cfg(not(windows))]
#[test]
fn paths_are_untouched_on_unix() {
    let r = repo();
    let weird = r"/tmp/\\?\literal";
    r.add(
        "launch-unix-1",
        "proj",
        "/tmp/proj",
        "claude",
        "local",
        None,
        None,
        Some(weird),
        Some(weird),
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .expect("insert");

    let found = r
        .find_by_launch_id("launch-unix-1")
        .expect("find ok")
        .expect("row exists");
    assert_eq!(found.launch_cwd.as_deref(), Some(weird));
    assert_eq!(found.workspace_path.as_deref(), Some(weird));
}

fn failed_launch_row(r: &HistoryRepository, launch_id: &str, pty: &str) -> i64 {
    r.add_with_pty_session(
        launch_id,
        "project",
        "/tmp/project",
        pty,
        "claude",
        "wsl",
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap()
}

/// 发号事件先到、失败事件后到：记 failed + 撤回 issued id + 留墓碑。
#[test]
fn mark_launch_failed_revokes_already_bound_issued_id() {
    let r = repo();
    let id = failed_launch_row(&r, "fail-launch", "pty-fail");
    r.update_resume_session_with_source_by_pty("pty-fail", "issued-1", "issued")
        .unwrap();

    assert_eq!(
        r.mark_launch_failed_by_pty("pty-fail", "native-cli-missing", Some("issued-1"))
            .unwrap(),
        Some(id)
    );
    let row = r.find_by_launch_id("fail-launch").unwrap().unwrap();
    assert_eq!(row.launch_status.as_deref(), Some(LAUNCH_STATUS_FAILED));
    assert_eq!(row.failure_reason.as_deref(), Some("native-cli-missing"));
    assert!(row.resume_session_id.is_none());
    assert_eq!(
        row.resume_source.as_deref(),
        Some("clear-tombstone:issued-1")
    );
}

/// 失败事件先到、发号绑定后到（WSL 下 1 s 内退出，绑定窗最长 12 s）：
/// 墓碑先写，晚到的同 id 绑定必须被拒，不能把失败启动重新标回有 id。
#[test]
fn mark_launch_failed_tombstone_blocks_late_issued_bind() {
    let r = repo();
    let id = failed_launch_row(&r, "fail-first", "pty-first");

    assert_eq!(
        r.mark_launch_failed_by_pty("pty-first", "native-cli-missing", Some("issued-2"))
            .unwrap(),
        Some(id)
    );
    let late = r
        .update_resume_session_with_source_by_pty("pty-first", "issued-2", "issued")
        .unwrap()
        .expect("row exists");
    assert!(
        late.resume_session_id.is_empty(),
        "late issued bind must be rejected"
    );
    let row = r.find_by_launch_id("fail-first").unwrap().unwrap();
    assert!(row.resume_session_id.is_none());
    assert_eq!(row.launch_status.as_deref(), Some(LAUNCH_STATUS_FAILED));
}

/// 默认发行版启动：请求不带 distro，行里 wsl_distro 为 NULL；事件带解析结果后补上，
/// 但用户显式选过的发行版不被覆盖。
#[test]
fn fill_wsl_distro_only_fills_null() {
    let r = repo();
    let id = failed_launch_row(&r, "distro-launch", "pty-distro");
    assert_eq!(
        r.fill_wsl_distro_by_pty_if_null("pty-distro", "Ubuntu")
            .unwrap(),
        Some(id)
    );
    let distro_of = |launch: &str| r.find_by_launch_id(launch).unwrap().unwrap().wsl_distro;
    assert_eq!(distro_of("distro-launch").as_deref(), Some("Ubuntu"));
    r.fill_wsl_distro_by_pty_if_null("pty-distro", "Debian")
        .unwrap();
    assert_eq!(distro_of("distro-launch").as_deref(), Some("Ubuntu"));
    assert_eq!(
        r.fill_wsl_distro_by_pty_if_null("pty-none", "Ubuntu")
            .unwrap(),
        None
    );
    assert_eq!(
        r.fill_wsl_distro_by_pty_if_null("pty-distro", "  ")
            .unwrap(),
        None
    );
}

/// 行上已是别的（真实）id 时只记状态，不动身份；无 issued id 时也只记状态。
#[test]
fn mark_launch_failed_keeps_foreign_identity_and_works_without_issued_id() {
    let r = repo();
    failed_launch_row(&r, "fail-foreign", "pty-foreign");
    r.update_resume_session_with_source_by_pty("pty-foreign", "real-id", "osc-title")
        .unwrap();
    r.mark_launch_failed_by_pty("pty-foreign", "native-cli-missing", Some("issued-3"))
        .unwrap();
    let row = r.find_by_launch_id("fail-foreign").unwrap().unwrap();
    assert_eq!(row.resume_session_id.as_deref(), Some("real-id"));
    assert_eq!(row.resume_source.as_deref(), Some("osc-title"));
    assert_eq!(row.launch_status.as_deref(), Some(LAUNCH_STATUS_FAILED));

    failed_launch_row(&r, "fail-noid", "pty-noid");
    r.mark_launch_failed_by_pty("pty-noid", "native-cli-missing", None)
        .unwrap();
    let row = r.find_by_launch_id("fail-noid").unwrap().unwrap();
    assert_eq!(row.launch_status.as_deref(), Some(LAUNCH_STATUS_FAILED));
    assert!(row.resume_source.is_none());

    assert_eq!(
        r.mark_launch_failed_by_pty("pty-missing", "native-cli-missing", None)
            .unwrap(),
        None
    );
}
