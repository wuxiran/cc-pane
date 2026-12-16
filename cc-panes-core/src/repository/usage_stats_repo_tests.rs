use super::*;

fn repo() -> UsageStatsRepository {
    let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
    UsageStatsRepository::new(db)
}

fn token_delta(token_input: u64) -> UsageStatsDelta {
    UsageStatsDelta {
        date: "2026-05-23".to_string(),
        cli_tool: "codex".to_string(),
        workspace_name: "main".to_string(),
        char_count: 0,
        token_input,
        token_output: 0,
        token_cache_read: 0,
        token_cache_creation: 0,
        turn_count: 0,
    }
}

#[test]
fn upsert_jsonl_stats_is_idempotent_for_same_path() {
    let repo = repo();
    // 第一次扫描某文件
    repo.upsert_jsonl_stats("/path/a.jsonl", &token_delta(100))
        .expect("first upsert");
    // 第二次扫描相同文件（内容更新到 250）— 应覆盖不累加
    repo.upsert_jsonl_stats("/path/a.jsonl", &token_delta(250))
        .expect("second upsert");

    let rows = repo
        .query_rows("2026-05-01", Some("main"))
        .expect("query rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].totals.token_input, 250,
        "second upsert should REPLACE, not accumulate"
    );
}

#[test]
fn upsert_jsonl_stats_different_paths_sum_via_query() {
    let repo = repo();
    repo.upsert_jsonl_stats("/path/a.jsonl", &token_delta(100))
        .expect("upsert a");
    repo.upsert_jsonl_stats("/path/b.jsonl", &token_delta(50))
        .expect("upsert b");

    let rows = repo
        .query_rows("2026-05-01", Some("main"))
        .expect("query rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].totals.token_input, 150,
        "GROUP BY should SUM across source_path"
    );
}

#[test]
fn upsert_pty_input_accumulates() {
    let repo = repo();
    let mut delta = UsageStatsDelta {
        date: "2026-05-23".to_string(),
        cli_tool: "claude".to_string(),
        workspace_name: "main".to_string(),
        char_count: 100,
        token_input: 0,
        token_output: 0,
        token_cache_read: 0,
        token_cache_creation: 0,
        turn_count: 0,
    };
    repo.upsert_pty_input(&delta).expect("first pty input");
    delta.char_count = 75;
    repo.upsert_pty_input(&delta).expect("second pty input");

    let rows = repo
        .query_rows("2026-05-01", Some("main"))
        .expect("query rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].totals.char_count, 175,
        "pty input should ADD, not REPLACE"
    );
}

#[test]
fn jsonl_and_pty_coexist_in_same_date_workspace() {
    let repo = repo();
    // jsonl 贡献 token
    repo.upsert_jsonl_stats(
        "/path/x.jsonl",
        &UsageStatsDelta {
            date: "2026-05-23".to_string(),
            cli_tool: "claude".to_string(),
            workspace_name: "main".to_string(),
            char_count: 0,
            token_input: 500,
            token_output: 200,
            token_cache_read: 0,
            token_cache_creation: 0,
            turn_count: 0,
        },
    )
    .expect("jsonl upsert");
    // PTY 贡献 char
    repo.upsert_pty_input(&UsageStatsDelta {
        date: "2026-05-23".to_string(),
        cli_tool: "claude".to_string(),
        workspace_name: "main".to_string(),
        char_count: 42,
        token_input: 0,
        token_output: 0,
        token_cache_read: 0,
        token_cache_creation: 0,
        turn_count: 0,
    })
    .expect("pty upsert");

    let rows = repo
        .query_rows("2026-05-01", Some("main"))
        .expect("query rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].totals.token_input, 500);
    assert_eq!(rows[0].totals.token_output, 200);
    assert_eq!(rows[0].totals.char_count, 42);
}

fn activity_delta(date: &str, ws: &str, tokens: u64, turns: u64) -> UsageStatsDelta {
    UsageStatsDelta {
        date: date.to_string(),
        cli_tool: "claude".to_string(),
        workspace_name: ws.to_string(),
        token_input: tokens,
        turn_count: turns,
        ..UsageStatsDelta::default()
    }
}

fn model_delta(date: &str, ws: &str, model: &str, tokens: u64) -> UsageModelDelta {
    UsageModelDelta {
        date: date.to_string(),
        cli_tool: "claude".to_string(),
        workspace_name: ws.to_string(),
        model: model.to_string(),
        token_output: tokens,
        ..UsageModelDelta::default()
    }
}

fn session(ws: &str, start: i64, end: i64, end_date: &str) -> UsageSessionRecord {
    UsageSessionRecord {
        cli_tool: "claude".to_string(),
        workspace_name: ws.to_string(),
        started_at_ms: start,
        ended_at_ms: end,
        end_date: end_date.to_string(),
        turn_count: 1,
    }
}

#[test]
fn replace_file_usage_writes_all_tables_and_queries_aggregate() {
    let repo = repo();
    repo.replace_file_usage(
        "/a.jsonl",
        &[
            activity_delta("2026-12-01", "main", 100, 3),
            // 只有提问、没有 token 的一天也要保存
            activity_delta("2026-12-02", "main", 0, 1),
        ],
        &[
            model_delta("2026-12-01", "main", "opus", 60),
            model_delta("2026-12-01", "main", "sonnet", 40),
        ],
        Some(&session("main", 0, 5_000, "2026-12-02")),
    )
    .expect("replace a");
    repo.replace_file_usage(
        "/b.jsonl",
        &[activity_delta("2026-12-01", "side", 50, 2)],
        &[model_delta("2026-12-01", "side", "opus", 50)],
        Some(&session("side", 0, 9_000, "2026-12-01")),
    )
    .expect("replace b");

    let days = repo.query_activity_days("2026-11-01", None).expect("days");
    let days: Vec<_> = days
        .iter()
        .map(|d| (d.date.as_str(), d.tokens, d.turns))
        .collect();
    assert_eq!(days, [("2026-12-01", 150, 5), ("2026-12-02", 0, 1)]);

    let models = repo.query_model_days("2026-11-01", None).expect("models");
    let models: Vec<_> = models
        .iter()
        .map(|m| (m.model.as_str(), m.tokens))
        .collect();
    assert_eq!(models, [("opus", 110), ("sonnet", 40)]);

    let (count, longest) = repo
        .query_session_summary("2026-11-01", None)
        .expect("sessions");
    assert_eq!(count, 2);
    assert_eq!(longest.expect("longest").duration_ms, 9_000);

    let (count, longest) = repo
        .query_session_summary("2026-11-01", Some("main"))
        .expect("filtered sessions");
    assert_eq!(count, 1);
    assert_eq!(longest.expect("longest").duration_ms, 5_000);
    let main_days = repo
        .query_activity_days("2026-11-01", Some("main"))
        .expect("filtered days");
    assert_eq!(main_days[0].tokens, 100);
}

#[test]
fn replace_file_usage_drops_stale_rows_of_the_same_file() {
    let repo = repo();
    repo.replace_file_usage(
        "/a.jsonl",
        &[activity_delta("2026-12-01", "main", 100, 3)],
        &[model_delta("2026-12-01", "main", "opus", 100)],
        Some(&session("main", 0, 5_000, "2026-12-01")),
    )
    .expect("first scan");
    repo.replace_file_usage(
        "/a.jsonl",
        &[activity_delta("2026-12-03", "main", 7, 1)],
        &[model_delta("2026-12-03", "main", "sonnet", 7)],
        None,
    )
    .expect("rescan");

    let days = repo.query_activity_days("2026-11-01", None).expect("days");
    assert_eq!(days.len(), 1);
    assert_eq!(days[0].date, "2026-12-03");
    let models = repo.query_model_days("2026-11-01", None).expect("models");
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].model, "sonnet");
    let (count, longest) = repo.query_session_summary("2026-11-01", None).unwrap();
    assert_eq!((count, longest), (0, None));

    repo.delete_jsonl_stats("/a.jsonl").expect("delete");
    assert!(repo
        .query_model_days("2026-11-01", None)
        .unwrap()
        .is_empty());
}
