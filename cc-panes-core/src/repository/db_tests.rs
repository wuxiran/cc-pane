include!("task_binding_report_revision_migration_tests.rs");
use super::migration_runner::{split_sql_statements, statement_head};
use super::*;

#[test]
fn test_fresh_database_migrates_to_latest() {
    let db = Database::new_in_memory().expect("should create in-memory db");
    let conn = db.connection().expect("should get connection");
    let version = Database::get_current_version(&conn).expect("should get version");
    assert_eq!(version, MIGRATIONS.last().unwrap().version);
}

fn columns_of(conn: &Connection, table: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .expect("pragma should prepare");
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .expect("pragma should run");
    rows.map(|r| r.expect("column name")).collect()
}

/// 首条 ALTER 撞上已存在的列时，**后续语句必须照常执行**。
/// 旧实现用 execute_batch + 整批容错，会在这里静默丢掉后面所有建表/加列/建索引。
#[test]
fn duplicate_column_only_skips_that_statement() {
    let conn = Connection::open_in_memory().expect("in-memory db");
    conn.execute_batch(
        "CREATE TABLE t (id INTEGER PRIMARY KEY, existing TEXT);
             CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now'))
             );",
    )
    .expect("seed schema");

    // 模拟一条迁移：首条 ALTER 必然撞车，后两条是真正要落地的东西
    let sql = "
            ALTER TABLE t ADD COLUMN existing TEXT;
            ALTER TABLE t ADD COLUMN added_after_duplicate TEXT;
            CREATE TABLE created_after_duplicate (id INTEGER PRIMARY KEY);
        ";
    for statement in split_sql_statements(sql) {
        if let Err(e) = conn.execute_batch(&statement) {
            assert!(
                e.to_string().contains("duplicate column name"),
                "only duplicate-column errors may be skipped, got: {e}"
            );
            continue;
        }
    }

    assert!(
        columns_of(&conn, "t").contains(&"added_after_duplicate".to_string()),
        "撞车语句之后的 ALTER 被吞掉了"
    );
    let created: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='created_after_duplicate'",
            [],
            |row| row.get(0),
        )
        .expect("count table");
    assert_eq!(created, 1, "撞车语句之后的 CREATE TABLE 被吞掉了");
}

/// v28 修复：schema 停在残缺 v27 形态的库，升级后必须补齐锚点列。
#[test]
fn migration_28_repairs_truncated_provenance_table() {
    let conn = Connection::open_in_memory().expect("in-memory db");
    // 复现事故现场：9 列的 provenance 表 + 版本号已记到 27
    conn.execute_batch(
        "CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now'))
             );
             CREATE TABLE terminal_sessions (session_id TEXT PRIMARY KEY, tab_id TEXT);
             -- v32 的 ALTER 需要 task_bindings 存在（真实库由更早迁移建出，fixture 补最小形态）
             CREATE TABLE task_bindings (id TEXT PRIMARY KEY);
             CREATE TABLE terminal_session_provenance (
                session_id TEXT PRIMARY KEY,
                daemon_generation INTEGER NOT NULL,
                birth_nonce TEXT NOT NULL,
                origin_instance_id TEXT,
                project_path TEXT NOT NULL,
                runtime_kind TEXT NOT NULL,
                cli_tool TEXT NOT NULL,
                resume_id TEXT,
                created_at_ms INTEGER NOT NULL
             );",
    )
    .expect("seed damaged schema");
    for version in 1..=27 {
        conn.execute(
            "INSERT INTO schema_migrations (version, description) VALUES (?1, 'seeded')",
            rusqlite::params![version],
        )
        .expect("seed version");
    }
    assert_eq!(columns_of(&conn, "terminal_session_provenance").len(), 9);

    Database::run_migrations(&conn).expect("repair migration should apply");

    let cols = columns_of(&conn, "terminal_session_provenance");
    for expected in [
        "origin_layout_id",
        "origin_tab_id",
        "origin_terminal_pane_id",
    ] {
        assert!(cols.contains(&expected.to_string()), "缺列 {expected}");
    }
    assert_eq!(
        Database::get_current_version(&conn).expect("version"),
        MIGRATIONS.last().unwrap().version
    );
}

/// 整库 schema 快照：表/列/索引全量，用于比对两遍迁移的结果是否逐字节一致。
fn schema_snapshot(conn: &Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare(
            "SELECT type, name, COALESCE(sql, '') FROM sqlite_master
                  WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
        )
        .expect("prepare schema query");
    let mut rows: Vec<String> = stmt
        .query_map([], |row| {
            Ok(format!(
                "{}|{}|{}",
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?
            ))
        })
        .expect("query schema")
        .map(|row| row.expect("schema row"))
        .collect();
    rows.sort();
    rows
}

/// 幂等加强：跑两遍后 schema 必须逐条相同，且第二遍走 up-to-date 短路
/// （版本数不增、不重复记录）。原用例只断言「第二遍不报错」——一条把
/// 所有表重建成空表的迁移也能满足它。
#[test]
fn migrations_run_twice_produce_an_identical_schema_and_take_the_up_to_date_path() {
    let db = Database::new_in_memory().expect("first init");
    let conn = db.connection().expect("connection");

    let first = schema_snapshot(&conn);
    let version_after_first = Database::get_current_version(&conn).expect("version");
    let recorded_after_first: i64 = conn
        .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .expect("count");

    Database::run_migrations(&conn).expect("second run");

    assert_eq!(schema_snapshot(&conn), first, "第二遍迁移改动了 schema");
    assert_eq!(
        Database::get_current_version(&conn).expect("version"),
        version_after_first
    );
    let recorded_after_second: i64 = conn
        .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .expect("count");
    assert_eq!(
        recorded_after_second, recorded_after_first,
        "up-to-date 分支不该再写 schema_migrations"
    );
    assert_eq!(recorded_after_second, MIGRATIONS.len() as i64);
}

/// 半途失败必须整条回滚：已执行的语句不留痕、版本号不记、重跑仍 pending。
///
/// 反面是最坏的一种库损坏——「版本号记了、DDL 只跑了一半」，迁移从此
/// 永久跳过，库静默缺表缺列（v26/v27 就是这么坏的，见 v28 修复迁移）。
/// 这里复刻 `run_migrations` 的单条迁移事务体，注入一条中途必失败的迁移。
#[test]
fn failed_migration_rolls_back_and_stays_pending() {
    let conn = Connection::open_in_memory().expect("in-memory db");
    conn.execute_batch(
        "CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now'))
             );",
    )
    .expect("seed schema_migrations");

    // 第 1 条成功建表，第 2 条引用不存在的表必然失败。
    let failing_sql = "
            CREATE TABLE half_applied (id INTEGER PRIMARY KEY);
            ALTER TABLE table_that_does_not_exist ADD COLUMN x TEXT;
        ";
    let version = 9_999_i64;

    let apply = |conn: &Connection| -> Result<(), AppError> {
        let tx = conn.unchecked_transaction().expect("begin tx");
        for statement in split_sql_statements(failing_sql) {
            if let Err(e) = tx.execute_batch(&statement) {
                if e.to_string().contains("duplicate column name") {
                    continue;
                }
                return Err(AppError::from(format!(
                    "Migration v{version} failed on statement `{}`: {e}",
                    statement_head(&statement)
                )));
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO schema_migrations (version, description) VALUES (?1, ?2)",
            rusqlite::params![version, "injected failure"],
        )
        .expect("record version");
        tx.commit().expect("commit");
        Ok(())
    };

    let error = apply(&conn).expect_err("injected migration must fail");
    assert!(error.to_string().contains("table_that_does_not_exist"));

    // ① 版本号没记
    let recorded: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version = ?1",
            rusqlite::params![version],
            |row| row.get(0),
        )
        .expect("count version");
    assert_eq!(recorded, 0, "失败的迁移不得写进 schema_migrations");
    assert_eq!(
        Database::get_current_version(&conn).expect("version"),
        0,
        "失败迁移不得推高当前版本"
    );

    // ② 已执行的语句被回滚
    let created: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='half_applied'",
            [],
            |row| row.get(0),
        )
        .expect("count table");
    assert_eq!(
        created, 0,
        "失败前建的表必须随事务回滚，否则库停在半应用形态"
    );

    // ③ 重跑仍是 pending（同样失败，且现场依旧干净）——不会被当成「已应用」跳过
    let again = apply(&conn).expect_err("still pending, so it fails again");
    assert!(again.to_string().contains("table_that_does_not_exist"));
    assert_eq!(Database::get_current_version(&conn).expect("version"), 0);
}

#[test]
fn migration_29_deduplicates_launch_ids_before_enforcing_uniqueness() {
    let conn = Connection::open_in_memory().expect("in-memory db");
    conn.execute_batch(
        "CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now'))
             );
             CREATE TABLE launch_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id TEXT NOT NULL,
                launched_at TEXT NOT NULL,
                pty_session_id TEXT,
                launch_cwd TEXT
             );
             CREATE TABLE task_bindings (id TEXT PRIMARY KEY);
             INSERT INTO launch_history (project_id, launched_at) VALUES
                ('duplicate', '2026-01-01T00:00:00Z'),
                ('duplicate', '2026-01-02T00:00:00Z'),
                ('same-time', '2026-01-03T00:00:00Z'),
                ('same-time', '2026-01-03T00:00:00Z');",
    )
    .expect("seed duplicate launch ids");
    for version in 1..=28 {
        conn.execute(
            "INSERT INTO schema_migrations (version, description) VALUES (?1, 'seeded')",
            rusqlite::params![version],
        )
        .expect("seed version");
    }

    Database::run_migrations(&conn).expect("v29 migration");

    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM launch_history", [], |row| row.get(0))
        .expect("count rows");
    assert_eq!(rows, 2);
    let kept_same_time_id: i64 = conn
        .query_row(
            "SELECT id FROM launch_history WHERE project_id = 'same-time'",
            [],
            |row| row.get(0),
        )
        .expect("kept same-time row");
    assert_eq!(kept_same_time_id, 4, "timestamp ties keep the largest id");
    assert!(conn
        .execute(
            "INSERT INTO launch_history (project_id, launched_at) VALUES ('duplicate', '2026-01-04')",
            [],
        )
        .is_err());
}

#[test]
fn migration_39_preserves_v38_observations_and_backfills_only_matching_cwd() {
    let db = Database::new_in_memory().unwrap();
    let conn = db.connection().unwrap();
    conn.execute_batch("ALTER TABLE terminal_sessions DROP COLUMN launch_cwd;
            DELETE FROM schema_migrations WHERE version >= 39;
            INSERT INTO terminal_sessions (session_id, tab_id, pane_id, project_path, created_at, saved_at)
            VALUES ('legacy-pty', 'tab', 'pane', '/repo', '2026', '2026');
            INSERT INTO launch_history (project_id, project_name, project_path, launched_at, pty_session_id, launch_cwd)
            VALUES ('launch', 'repo', '/repo', '2026', 'legacy-pty', '/worktree');").unwrap();
    Database::run_migrations(&conn).unwrap();
    let read = || {
        conn.query_row("SELECT project_path, launch_cwd FROM terminal_sessions WHERE session_id = 'legacy-pty'", [],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))).unwrap()
    };
    assert_eq!(read(), ("/repo".into(), "/worktree".into()));
    Database::run_migrations(&conn).unwrap();
    assert_eq!(read(), ("/repo".into(), "/worktree".into()));
}

#[test]
fn migration_30_preserves_v29_rows_with_a_null_model_id() {
    let conn = Connection::open_in_memory().expect("in-memory db");
    conn.execute_batch(
        "CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now'))
             );
             INSERT INTO schema_migrations (version, description) VALUES (29, 'seeded v29');
             CREATE TABLE launch_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id TEXT NOT NULL,
                project_name TEXT NOT NULL,
                project_path TEXT NOT NULL,
                launched_at TEXT NOT NULL,
                provider_id TEXT,
                pty_session_id TEXT,
                launch_cwd TEXT
             );
             CREATE TABLE task_bindings (id TEXT PRIMARY KEY);
             INSERT INTO launch_history (
                project_id, project_name, project_path, launched_at, provider_id
             ) VALUES ('legacy-launch', 'Legacy', '/legacy', '2026-01-01', 'provider-a');",
    )
    .expect("seed v29 database");

    Database::run_migrations(&conn).expect("v30 migration");

    let (project_id, model_id): (String, Option<String>) = conn
        .query_row(
            "SELECT project_id, model_id FROM launch_history WHERE project_id = 'legacy-launch'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("read migrated row");
    assert_eq!(project_id, "legacy-launch");
    assert_eq!(model_id, None);
    Database::run_migrations(&conn).expect("v30 migration remains idempotent");
}

/// v35 治存量：orchestrator 过去硬写 `origin_*: None`，那些会话被身份核对拦下且
/// 永远补不回来（凭证 ON CONFLICT DO NOTHING，backfill 只找整行缺失）。
#[test]
fn migration_35_backfills_birth_anchors_from_the_observation_row() {
    let db = Database::new_in_memory().expect("in-memory db");
    let conn = db.connection().expect("connection");
    conn.execute_batch(
        "INSERT INTO terminal_sessions (
                session_id, tab_id, pane_id, project_path, cli_tool,
                created_at, saved_at, terminal_pane_id, layout_id
             ) VALUES
                ('dispatched', 'tab-1', 'pane-1', '/repo', 'claude', '', '', 'leaf-1', 'layout-1'),
                ('observed-elsewhere', 'tab-2', 'pane-2', '/repo', 'claude', '', '', NULL, NULL);

             INSERT INTO terminal_session_provenance (
                session_id, daemon_generation, birth_nonce, project_path,
                runtime_kind, cli_tool, created_at_ms
             ) VALUES
                ('dispatched', 1, 'nonce-1', '/repo', 'local', 'claude', 1),
                ('observed-elsewhere', 1, 'nonce-2', '/repo', 'local', 'claude', 1),
                ('no-observation', 1, 'nonce-3', '/repo', 'local', 'claude', 1);",
    )
    .expect("seed rows written before the fix");
    // new_in_memory 已跑到最新版；把版本退回去让 v35 重跑这批种子数据。
    conn.execute("DELETE FROM schema_migrations WHERE version >= 35", [])
        .expect("rewind to pre-v35");

    Database::run_migrations(&conn).expect("v35 migration");

    let anchors = |session_id: &str| -> (Option<String>, Option<String>) {
        conn.query_row(
            "SELECT origin_tab_id, origin_terminal_pane_id
                   FROM terminal_session_provenance WHERE session_id = ?1",
            rusqlite::params![session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("read provenance")
    };

    assert_eq!(
        anchors("dispatched"),
        (Some("tab-1".to_string()), Some("leaf-1".to_string())),
        "观测行锚点齐全时应回填"
    );
    // 只在观测行确实带锚点时回填，绝不凭空造值——造出来的假锚点会让身份核对
    // 形同虚设，比继续拦着更糟。
    assert_eq!(
        anchors("observed-elsewhere"),
        (None, None),
        "观测行没有 terminal_pane_id 时不得回填"
    );
    assert_eq!(
        anchors("no-observation"),
        (None, None),
        "没有观测行时不得回填"
    );

    Database::run_migrations(&conn).expect("v35 remains idempotent");
}

#[test]
fn migration_41_removes_legacy_credentials_but_keeps_metrics() {
    let db = Database::new_in_memory().unwrap();
    let conn = db.connection().unwrap();
    // 回放从 v41 起的全部迁移（v42 的 ALTER 撞上已存在列时按语句跳过）。
    conn.execute("DELETE FROM schema_migrations WHERE version >= 41", [])
        .unwrap();
    conn.execute("INSERT INTO heavy_commands (session_id,cmd_normalized,cmd_redacted,started_at,created_at,duration_ms) VALUES ('s','export token=SECRET','password=*** secret suffix',1,1,42)", []).unwrap();
    Database::run_migrations(&conn).unwrap();
    let (key, display, duration): (String, String, i64) = conn
        .query_row(
            "SELECT cmd_normalized,cmd_redacted,duration_ms FROM heavy_commands",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(key, "(legacy command)");
    assert_eq!(display, "[legacy command text removed for privacy]");
    assert_eq!(duration, 42);
}

#[test]
fn migration_versions_are_unique_and_strictly_increasing() {
    for pair in MIGRATIONS.windows(2) {
        assert!(
            pair[0].version < pair[1].version,
            "migration v{} must come before v{}",
            pair[0].version,
            pair[1].version
        );
    }
}

#[test]
fn migration_42_adds_launch_failure_columns_after_v41_privacy_cleanup() {
    let db = Database::new_in_memory().unwrap();
    let conn = db.connection().unwrap();
    // 回到 v40：撤掉 v41/v42 的版本记录与 v42 新增的列，模拟已发布版本的库。
    conn.execute("DELETE FROM schema_migrations WHERE version >= 41", [])
        .unwrap();
    conn.execute_batch(
        "ALTER TABLE launch_history DROP COLUMN launch_status;
             ALTER TABLE launch_history DROP COLUMN failure_reason;",
    )
    .unwrap();
    conn.execute("INSERT INTO heavy_commands (session_id,cmd_normalized,cmd_redacted,started_at,created_at,duration_ms) VALUES ('s','export token=SECRET','token=***',1,1,7)", []).unwrap();
    Database::run_migrations(&conn).unwrap();

    let display: String = conn
        .query_row("SELECT cmd_redacted FROM heavy_commands", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(display, "[legacy command text removed for privacy]");
    let columns: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('launch_history')")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(columns.iter().any(|c| c == "launch_status"));
    assert!(columns.iter().any(|c| c == "failure_reason"));
    let applied: Vec<i64> = conn
        .prepare("SELECT version FROM schema_migrations WHERE version >= 41 ORDER BY version")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        applied,
        [41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60]
    );
}

#[test]
fn migration_46_adds_a_null_provider_account_to_existing_rows() {
    let db = Database::new_in_memory().unwrap();
    let conn = db.connection().unwrap();
    // 回到 v45：撤掉 v46 的版本记录和它加的两列，模拟已发布版本的库。
    conn.execute("DELETE FROM schema_migrations WHERE version >= 46", [])
        .unwrap();
    conn.execute_batch(
        "ALTER TABLE launch_history DROP COLUMN provider_account_id;
             ALTER TABLE terminal_sessions DROP COLUMN provider_account_id;
             INSERT INTO launch_history (
                project_id, project_name, project_path, launched_at, provider_id
             ) VALUES ('legacy-launch', 'Legacy', '/legacy', '2026-01-01', 'provider-a');
             INSERT INTO terminal_sessions (
                session_id, tab_id, pane_id, project_path, provider_id, created_at, saved_at
             ) VALUES ('legacy-session', 'tab', 'pane', '/legacy', 'provider-a', '2026-01-01', '2026-01-01');",
    )
    .unwrap();

    Database::run_migrations(&conn).expect("v46 migration");

    for (table, key, id) in [
        ("launch_history", "project_id", "legacy-launch"),
        ("terminal_sessions", "session_id", "legacy-session"),
    ] {
        let (provider_id, account_id): (Option<String>, Option<String>) = conn
            .query_row(
                &format!("SELECT provider_id, provider_account_id FROM {table} WHERE {key} = ?1"),
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("read migrated row");
        assert_eq!(provider_id.as_deref(), Some("provider-a"), "{table}");
        assert_eq!(account_id, None, "{table}");
    }
    assert_eq!(
        Database::get_current_version(&conn).unwrap(),
        MIGRATIONS.last().unwrap().version
    );
    Database::run_migrations(&conn).expect("v46 migration remains idempotent");
}

#[test]
fn migration_47_links_issues_and_keeps_existing_todos() {
    let db = Database::new_in_memory().unwrap();
    let conn = db.connection().unwrap();
    // 回到 v46：撤掉 v47 的记录、索引和列，模拟已发布版本的库。
    conn.execute("DELETE FROM schema_migrations WHERE version >= 47", [])
        .unwrap();
    conn.execute_batch(
        "DROP INDEX idx_todos_issue_url;
             ALTER TABLE todos DROP COLUMN issue_url;
             ALTER TABLE todos DROP COLUMN issue_number;
             INSERT INTO todos (id, title, status, priority, scope, tags, sort_order, created_at, updated_at)
             VALUES ('legacy', 'Legacy', 'todo', 'medium', 'global', '[]', 0, '2026-01-01', '2026-01-01');",
    )
    .unwrap();

    Database::run_migrations(&conn).expect("v47 migration");

    let (url, number): (Option<String>, Option<i64>) = conn
        .query_row(
            "SELECT issue_url, issue_number FROM todos WHERE id = 'legacy'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((url, number), (None, None));
    let insert = "INSERT INTO todos (id, title, status, priority, scope, tags, sort_order, created_at, updated_at, issue_url)
             VALUES (?1, 't', 'todo', 'medium', 'project', '[]', 0, 'x', 'x', 'https://github.com/o/r/issues/1')";
    conn.execute(insert, ["a"]).unwrap();
    assert!(
        conn.execute(insert, ["b"]).is_err(),
        "issue_url must be unique"
    );
    Database::run_migrations(&conn).expect("v47 migration remains idempotent");
}

/// V51 adds the claim columns to a V50 database, backfills claimed_at for rows
/// already claimed, and replays safely over its own columns.
#[test]
fn migration_v51_adds_claim_generation_and_backfills_claimed_at() {
    let db = Database::new_in_memory().unwrap();
    let conn = db.connection().unwrap();
    // Rebuild workflow tables as V48 created them, i.e. a V50 database.
    conn.execute_batch(
        "DROP TABLE workflow_tasks; DROP TABLE workflow_stages; DROP TABLE workflows;
             DELETE FROM schema_migrations WHERE version >= 51;",
    )
    .unwrap();
    let v48 = MIGRATIONS.iter().find(|m| m.version == 48).unwrap();
    conn.execute_batch(v48.up_sql).unwrap();
    conn.execute_batch(
        "INSERT INTO workflow_tasks (workflow_id, stage_index, task_key, spec_json, pool,
                status, updated_at)
             VALUES ('wf', 0, 'claimed', '{}', 'claude', 'claimed', '2026-01-01T00:00:00+00:00'),
                    ('wf', 0, 'pending', '{}', 'claude', 'pending', '2026-01-02T00:00:00+00:00');",
    )
    .unwrap();

    type Row = (i64, Option<String>, Option<String>);
    let read = |key: &str| -> Row {
        conn.query_row(
            "SELECT claim_generation, claimed_at, receipt_binding_id FROM workflow_tasks
                 WHERE task_key = ?1",
            [key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
    };
    Database::run_migrations(&conn).unwrap();
    assert_eq!(
        Database::get_current_version(&conn).unwrap(),
        MIGRATIONS.last().unwrap().version
    );
    assert_eq!(
        read("claimed"),
        (0, Some("2026-01-01T00:00:00+00:00".to_string()), None)
    );
    assert_eq!(read("pending"), (0, None, None));

    // Values written after V51 survive a replay over its own columns (each
    // ALTER is skipped; the backfill only fills a missing claimed_at).
    conn.execute(
        "UPDATE workflow_tasks SET claim_generation = 7,
                claimed_at = '2026-03-03T03:03:03+00:00', receipt_binding_id = 'child'
             WHERE task_key = 'claimed'",
        [],
    )
    .unwrap();
    conn.execute("DELETE FROM schema_migrations WHERE version = 51", [])
        .unwrap();
    Database::run_migrations(&conn).unwrap();
    assert_eq!(
        Database::get_current_version(&conn).unwrap(),
        MIGRATIONS.last().unwrap().version
    );
    assert_eq!(
        read("claimed"),
        (
            7,
            Some("2026-03-03T03:03:03+00:00".to_string()),
            Some("child".to_string())
        )
    );
    assert_eq!(read("pending"), (0, None, None));
}

#[test]
fn migration_42_tolerates_columns_from_prerelease_launch_branch() {
    // fix/wsl-launch 的预发布构建曾把这两列记作 v41；这类库再跑 v42 时
    // ALTER 会撞上已存在列，必须按语句跳过而不是让启动失败。
    let db = Database::new_in_memory().unwrap();
    let conn = db.connection().unwrap();
    conn.execute("DELETE FROM schema_migrations WHERE version = 42", [])
        .unwrap();
    Database::run_migrations(&conn).expect("v42 must tolerate pre-existing columns");
    assert_eq!(
        Database::get_current_version(&conn).unwrap(),
        MIGRATIONS.last().unwrap().version
    );
}

#[test]
fn test_all_tables_exist_after_migration() {
    let db = Database::new_in_memory().expect("should create db");
    let conn = db.connection().expect("should get connection");

    let tables = [
        "projects",
        "launch_history",
        "todos",
        "todo_subtasks",
        "todo_activities",
        "specs",
        "terminal_sessions",
        "task_bindings",
        "usage_stats",
        "usage_scan_state",
        "usage_model_stats",
        "usage_sessions",
        "schema_migrations",
        "runner_profiles",
        "runner_instances",
        "port_claims",
        "layout_snapshots",
        "session_index",
        "session_scan_state",
        "task_queue_runtime",
        "terminal_task_queues",
        "terminal_task_queue_items",
        "terminal_task_queue_permission_decisions",
        "media_nodes",
        "media_runs",
        "media_assets",
        "media_run_assets",
        "media_edges",
        "drama_projects",
        "drama_episodes",
        "drama_shots",
        "heavy_commands",
        "orchestration_leases",
    ];
    for table in &tables {
        let exists: bool = conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |row| row.get(0),
            )
            .unwrap_or(false);
        assert!(exists, "Table '{}' should exist", table);
    }
}

#[test]
fn migration_v37_media_schema_is_available_and_idempotent() {
    let db = Database::new_in_memory().expect("should create db");
    let conn = db.connection().expect("should get connection");
    let version: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .expect("schema version");
    assert_eq!(version, MIGRATIONS.last().unwrap().version);

    let run_columns = conn
        .prepare("PRAGMA table_info(media_runs)")
        .expect("run columns")
        .query_map([], |row| row.get::<_, String>(1))
        .expect("query run columns")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect run columns");
    for expected in [
        "client_request_id",
        "request_json",
        "status",
        "attempt",
        "execution_fingerprint",
        "priority",
        "cache_policy",
    ] {
        assert!(run_columns.iter().any(|column| column == expected));
    }

    // A second migration pass must be a no-op and preserve the same version.
    Database::run_migrations(&conn).expect("migrations should be idempotent");
    let version_after: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .expect("schema version after rerun");
    assert_eq!(version_after, MIGRATIONS.last().unwrap().version);
}

#[test]
fn test_task_bindings_plan_collaboration_columns_exist() {
    let db = Database::new_in_memory().expect("should create db");
    let conn = db.connection().expect("should get connection");
    let mut stmt = conn
        .prepare("PRAGMA table_info(task_bindings)")
        .expect("should prepare pragma");
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .expect("should query columns")
        .collect::<Result<Vec<_>, _>>()
        .expect("should collect columns");

    for expected in [
        "role",
        "parent_id",
        "plan_path",
        "normalized_plan_path",
        "pane_id",
        "tab_id",
        "resume_id",
        "metadata",
        "worker_kind",
    ] {
        assert!(
            columns.iter().any(|column| column == expected),
            "task_bindings should have column '{}'",
            expected
        );
    }
}

/// V23 数据清洗：对存量污染行剥 `\\?\`，且重复执行幂等。
/// 见 docs/35-unc-path-contamination.md。
#[test]
fn migration_v23_strips_verbatim_prefix_and_is_idempotent() {
    let db = Database::new_in_memory().expect("should create db");
    let conn = db.connection().expect("conn");

    // 迁移已在建库时跑过，这里手动种入污染行再重放 v23 的 SQL。
    conn.execute_batch(
        r"
            INSERT INTO launch_history (project_id, project_name, project_path, launched_at, launch_cwd, workspace_path)
            VALUES
              ('dirty',      'p', 'C:\p', '2026-01-01', '\\?\C:\Users\me\proj', '\\?\C:\ws'),
              ('clean',      'p', 'C:\p', '2026-01-01', 'C:\Users\me\proj',     'C:\ws'),
              ('unc',        'p', 'C:\p', '2026-01-01', '\\?\UNC\server\share', NULL),
              ('unixish',    'p', '/p',   '2026-01-01', '/home/me/proj',        NULL);
            ",
    )
    .expect("seed");

    let v23 = MIGRATIONS
        .iter()
        .find(|m| m.version == 23)
        .expect("v23 exists");

    let read = |id: &str| -> (Option<String>, Option<String>) {
        conn.query_row(
            "SELECT launch_cwd, workspace_path FROM launch_history WHERE project_id = ?1",
            rusqlite::params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("row")
    };

    for pass in 1..=2 {
        conn.execute_batch(v23.up_sql).expect("apply v23");

        // 污染行被剥干净
        assert_eq!(
            read("dirty"),
            (
                Some(r"C:\Users\me\proj".to_string()),
                Some(r"C:\ws".to_string())
            ),
            "pass {pass}: dirty row should be stripped"
        );
        // 干净行、`\\?\UNC\` 行、Unix 风格路径一律不动
        assert_eq!(
            read("clean"),
            (
                Some(r"C:\Users\me\proj".to_string()),
                Some(r"C:\ws".to_string())
            ),
            "pass {pass}: clean row must not be rewritten"
        );
        assert_eq!(
            read("unc").0,
            Some(r"\\?\UNC\server\share".to_string()),
            "pass {pass}: \\\\?\\UNC\\ cannot be naively stripped"
        );
        assert_eq!(
            read("unixish").0,
            Some("/home/me/proj".to_string()),
            "pass {pass}: unix path must not be rewritten"
        );
    }
}

#[test]
fn migration_57_preserves_unbound_launches() {
    let db = Database::new_in_memory().unwrap();
    let conn = db.connection().unwrap();
    conn.execute_batch(
        "DELETE FROM schema_migrations WHERE version >= 57;
         ALTER TABLE launch_history DROP COLUMN launcher_command;
         ALTER TABLE launch_history DROP COLUMN transcript_root;
         INSERT INTO launch_history (project_id, project_name, project_path, launched_at, resume_session_id)
         VALUES ('old', 'p', '/p', '2026-01-01', 'original');",
    ).unwrap();
    Database::run_migrations(&conn).unwrap();
    Database::run_migrations(&conn).unwrap();
    let original: String = conn
        .query_row(
            "SELECT resume_session_id FROM launch_history WHERE project_id='old'
         AND launcher_command IS NULL AND transcript_root IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(original, "original");
}
