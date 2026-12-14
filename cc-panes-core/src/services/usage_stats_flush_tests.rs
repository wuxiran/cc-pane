//! docs/123 S2b（Codex S2 第二轮 #10）：flush 写库失败时增量不丢；后台写库开关。

use super::UsageStatsService;
use crate::repository::{Database, HistoryRepository, UsageStatsRepository};
use crate::services::LaunchHistoryService;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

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

#[test]
fn background_write_gate_defaults_open_and_follows_the_setter() {
    let (service, _db) = service();
    assert!(service.background_write_gate.allows_writes());
    let open = Arc::new(AtomicBool::new(false));
    let flag = open.clone();
    service.set_background_write_gate(move || flag.load(Ordering::SeqCst));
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
    service.set_background_write_gate(move || flag.load(Ordering::SeqCst));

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
