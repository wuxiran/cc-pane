//! docs/123 S2b（Codex S2 第二轮 #10）：flush 写库失败时增量不丢；后台写库开关。

use super::UsageStatsService;
use crate::repository::{Database, HistoryRepository, UsageStatsRepository};
use crate::services::LaunchHistoryService;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn usage_scanner(cli: &str) -> &'static dyn crate::services::cli_sessions::UsageScanner {
    crate::services::cli_sessions::store(cli)
        .and_then(|store| store.usage_scanner())
        .unwrap()
}

fn service() -> (Arc<UsageStatsService>, Arc<Database>) {
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db.clone(),
    ))));
    let service = Arc::new(UsageStatsService::new(
        Arc::new(UsageStatsRepository::new(db.clone())),
        history,
    ));
    (service, db)
}

fn stored_chars(db: &Database) -> i64 {
    db.connection()
        .expect("conn")
        .query_row(
            "SELECT COALESCE(SUM(char_count), 0) FROM usage_stats",
            [],
            |row| row.get(0),
        )
        .expect("sum")
}

#[test]
fn failed_flush_keeps_the_deltas_for_the_next_flush() {
    let (service, db) = service();
    service.record_input_chars("pty-a", 7).expect("record");
    service.record_input_chars("pty-b", 5).expect("record");

    db.set_query_only(true).expect("read only");
    service.flush_pending().expect_err("read-only flush fails");
    assert_eq!(stored_chars(&db), 0);

    service.record_input_chars("pty-a", 3).expect("record more");
    db.set_query_only(false).expect("writable");
    service.flush_pending().expect("flush");
    assert_eq!(stored_chars(&db), 15, "nothing lost, nothing doubled");

    service.flush_pending().expect("empty flush");
    assert_eq!(stored_chars(&db), 15, "flushed deltas are not re-applied");
}

/// 中途失败：已写进去的不放回（否则下次重复计数），没写的放回。HashMap 顺序随机，
/// 失败项落在中间的轮次才区分「放回剩余」和「全部放回」，所以多跑几轮。
#[test]
fn partially_failed_flush_restores_only_the_unsaved_deltas() {
    for round in 0..12 {
        let (service, db) = service();
        {
            let mut pending = service.pending_inputs.lock().expect("pending");
            for (index, cli) in ["a", "b", "c", "d", "e", "bad"].into_iter().enumerate() {
                pending.insert(
                    super::UsageKey {
                        date: "2026-12-14".to_string(),
                        cli_tool: cli.to_string(),
                        workspace_name: "ws".to_string(),
                    },
                    10 + index as u64,
                );
            }
        }
        let expected: i64 = (10..16).sum();
        let conn = db.connection().expect("conn");
        conn.execute_batch(
            "CREATE TEMP TRIGGER fail_bad BEFORE INSERT ON usage_stats
             WHEN NEW.cli_tool = 'bad' BEGIN SELECT RAISE(ABORT, 'injected'); END;",
        )
        .expect("trigger");
        drop(conn);
        service.flush_pending().expect_err("bad delta fails");
        db.connection()
            .expect("conn")
            .execute_batch("DROP TRIGGER fail_bad;")
            .expect("drop trigger");
        service.flush_pending().expect("retry");
        assert_eq!(stored_chars(&db), expected, "round {round}");
    }
}

#[tokio::test]
async fn flush_cycle_respects_the_gate() {
    let (service, db) = service();
    service.record_input_chars("pty-a", 4).expect("record");
    let open = Arc::new(AtomicBool::new(false));
    let flag = open.clone();
    service.set_background_write_gate(move || {
        flag.load(Ordering::SeqCst)
            .then(crate::services::BackgroundWritePermit::unrestricted)
    });
    service.clone().flush_cycle().await;
    assert_eq!(stored_chars(&db), 0, "closed gate: nothing flushed");
    open.store(true, Ordering::SeqCst);
    service.clone().flush_cycle().await;
    assert_eq!(stored_chars(&db), 4);
}

#[test]
fn background_write_gate_defaults_open_and_follows_the_setter() {
    let (service, _db) = service();
    assert!(service.background_write_gate.allows_writes());
    let open = Arc::new(AtomicBool::new(false));
    let flag = open.clone();
    service.set_background_write_gate(move || {
        flag.load(Ordering::SeqCst)
            .then(crate::services::BackgroundWritePermit::unrestricted)
    });
    assert!(!service.background_write_gate.allows_writes());
    open.store(true, Ordering::SeqCst);
    assert!(service.background_write_gate.allows_writes());
}

#[tokio::test]
async fn closed_gate_skips_the_background_scan_and_open_gate_scans() {
    let home = tempfile::tempdir().expect("home");
    let project = home
        .path()
        .join(".claude")
        .join("projects")
        .join("-tmp-gate");
    std::fs::create_dir_all(&project).expect("project");
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    std::fs::write(
        project.join("11111111-2222-3333-4444-555555555555.jsonl"),
        format!(
            "{{\"type\":\"assistant\",\"timestamp\":\"{now}\",\"requestId\":\"r1\",\"message\":{{\"id\":\"m1\",\"model\":\"claude-opus-4-5\",\"usage\":{{\"input_tokens\":100,\"output_tokens\":20}}}}}}\n"
        ),
    )
    .expect("transcript");
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db.clone(),
    ))));
    let service = Arc::new(UsageStatsService::new_with_isolated_scan_home(
        Arc::new(UsageStatsRepository::new(db.clone())),
        history,
        home.path().to_path_buf(),
    ));
    let rows = |db: &Database| -> i64 {
        db.connection()
            .expect("conn")
            .query_row("SELECT COUNT(*) FROM usage_stats", [], |row| row.get(0))
            .expect("count")
    };
    let open = Arc::new(AtomicBool::new(false));
    let flag = open.clone();
    service.set_background_write_gate(move || {
        flag.load(Ordering::SeqCst)
            .then(crate::services::BackgroundWritePermit::unrestricted)
    });

    service
        .clone()
        .refresh_usage_stats_from_cache_logged()
        .await;
    assert_eq!(rows(&db), 0, "closed gate: the scan must not write");

    open.store(true, Ordering::SeqCst);
    service
        .clone()
        .refresh_usage_stats_from_cache_logged()
        .await;
    assert!(rows(&db) > 0, "open gate: the scan writes");
}

/// docs/123 S2b 第二轮：flush 每条增量写库前取许可；取不到就把剩下的全部留在内存里。
#[test]
fn flush_without_a_permit_keeps_every_delta() {
    let (service, db) = service();
    service.record_input_chars("pty-a", 7).expect("record");
    service.record_input_chars("pty-b", 5).expect("record");
    let open = Arc::new(AtomicBool::new(false));
    let flag = open.clone();
    service.set_background_write_gate(move || {
        flag.load(Ordering::SeqCst)
            .then(crate::services::BackgroundWritePermit::unrestricted)
    });
    service
        .flush_pending()
        .expect("paused flush is not an error");
    assert_eq!(stored_chars(&db), 0);
    open.store(true, Ordering::SeqCst);
    service.flush_pending().expect("flush");
    assert_eq!(stored_chars(&db), 12, "nothing lost while paused");
}

/// docs/123 S2b 第二轮 HIGH：已经开始的扫描在写库前取许可；取不到就报「暂停」，不写。
#[test]
fn usage_scan_file_writes_nothing_without_a_permit() {
    let home = tempfile::tempdir().expect("home");
    let path = home
        .path()
        .join("11111111-2222-3333-4444-555555555555.jsonl");
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    std::fs::write(
        &path,
        format!(
            "{{\"type\":\"assistant\",\"timestamp\":\"{now}\",\"requestId\":\"r1\",\"message\":{{\"id\":\"m1\",\"model\":\"claude-opus-4-5\",\"usage\":{{\"input_tokens\":100,\"output_tokens\":20}}}}}}\n"
        ),
    )
    .expect("transcript");
    let (service, db) = service();
    service.set_background_write_gate(|| None);
    let error = service
        .scan_file(usage_scanner("claude"), &path)
        .expect_err("paused");
    assert_eq!(error.to_string(), crate::services::BACKGROUND_WRITES_PAUSED);
    let rows: i64 = db
        .connection()
        .expect("conn")
        .query_row(
            "SELECT (SELECT COUNT(*) FROM usage_stats) + (SELECT COUNT(*) FROM usage_scan_state)",
            [],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(rows, 0);
}

/// docs/123 S2b 第三轮 HIGH：归属工作空间要重新打开并解析会话文件（Codex / Pi），必须在
/// 取写库许可**之前**做完。gate 在发许可的那一刻删掉会话文件：先取许可再归属的实现
/// 读不到 `session_meta`，退回文件名作会话 id，落到全局工作空间。
#[test]
fn usage_scan_resolves_the_workspace_before_taking_the_permit() {
    let home = tempfile::tempdir().expect("home");
    let path = home.path().join("rollout-file-stem.jsonl");
    std::fs::write(
        &path,
        concat!(
            "{\"type\":\"session_meta\",\"timestamp\":\"2026-12-01T10:00:00.000Z\",\"payload\":{\"id\":\"codex-sess\",\"cwd\":\"/workspace/a\"}}\n",
            "{\"type\":\"event_msg\",\"timestamp\":\"2026-12-01T10:00:01.000Z\",\"payload\":{\"type\":\"user_message\",\"message\":\"hi\"}}\n",
        ),
    )
    .expect("transcript");
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db.clone(),
    ))));
    history
        .add_with_pty_session(
            "p",
            "p",
            "/workspace/a",
            "pty-codex",
            "codex",
            "local",
            None,
            Some("ws-a"),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("launch");
    history
        .update_resume_session_with_source_by_pty("pty-codex", "codex-sess", "issued")
        .expect("bind");
    let service = Arc::new(UsageStatsService::new(
        Arc::new(UsageStatsRepository::new(db.clone())),
        history,
    ));
    let doomed = path.clone();
    service.set_background_write_gate(move || {
        let _ = std::fs::remove_file(&doomed);
        Some(crate::services::BackgroundWritePermit::unrestricted())
    });
    service
        .scan_file(usage_scanner("codex"), &path)
        .expect("scan");
    let workspaces: Vec<String> = db
        .connection()
        .expect("conn")
        .prepare("SELECT DISTINCT workspace_name FROM usage_stats")
        .expect("prepare")
        .query_map([], |row| row.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert_eq!(workspaces, vec!["ws-a".to_string()]);
}

/// docs/123 S2b 第三轮 MEDIUM：算法版本要重置、却拿不到许可时，整轮扫描必须停下，
/// 不能带着旧的 scan_state 接着扫（之后的许可照常发，旧实现就会写进行）。
#[test]
fn deferred_algo_reset_stops_the_whole_scan() {
    let home = tempfile::tempdir().expect("home");
    let project = home
        .path()
        .join(".claude")
        .join("projects")
        .join("-tmp-algo");
    std::fs::create_dir_all(&project).expect("project");
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    std::fs::write(
        project.join("11111111-2222-3333-4444-555555555555.jsonl"),
        format!(
            "{{\"type\":\"assistant\",\"timestamp\":\"{now}\",\"requestId\":\"r1\",\"message\":{{\"id\":\"m1\",\"model\":\"claude-opus-4-5\",\"usage\":{{\"input_tokens\":100,\"output_tokens\":20}}}}}}\n"
        ),
    )
    .expect("transcript");
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db.clone(),
    ))));
    let service = Arc::new(UsageStatsService::new_with_isolated_scan_home(
        Arc::new(UsageStatsRepository::new(db.clone())),
        history,
        home.path().to_path_buf(),
    ));
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = calls.clone();
    service.set_background_write_gate(move || {
        (counter.fetch_add(1, Ordering::SeqCst) > 0)
            .then(crate::services::BackgroundWritePermit::unrestricted)
    });
    service
        .refresh_usage_stats_from_cache()
        .expect("paused is not an error");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "only the reset asked");
    let rows: i64 = db
        .connection()
        .expect("conn")
        .query_row(
            "SELECT (SELECT COUNT(*) FROM usage_stats) + (SELECT COUNT(*) FROM usage_scan_state)",
            [],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(rows, 0, "nothing scanned with stale scan state");
}
