use super::*;
use crate::repository::{Database, HistoryRepository};
use chrono::{DateTime, Duration as ChronoDuration, SecondsFormat, Utc};
use std::fs;
use std::path::Path;

fn service(home: &Path) -> UsageStatsService {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db.clone(),
    ))));
    UsageStatsService::new_with_isolated_scan_home(
        Arc::new(UsageStatsRepository::new(db)),
        history,
        home.to_path_buf(),
    )
}

/// 同一个 `now` 往前推：分别取 `Utc::now()` 会让时间戳之间多出毫秒级抖动，
/// 截到毫秒后时长偶尔差 1ms（CI 上见过 1200001 ≠ 1200000）。
fn ts(now: DateTime<Utc>, offset_minutes: i64) -> String {
    (now - ChronoDuration::minutes(offset_minutes)).to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[test]
fn scanning_a_transcript_feeds_heatmap_models_and_sessions() {
    let home = tempfile::tempdir().unwrap();
    let project = home
        .path()
        .join(".claude")
        .join("projects")
        .join("-tmp-demo");
    fs::create_dir_all(&project).unwrap();
    let now = Utc::now();
    let (start, mid, end) = (ts(now, 30), ts(now, 20), ts(now, 10));
    let lines = [
        format!(
            r#"{{"type":"user","uuid":"u1","timestamp":"{start}","message":{{"role":"user","content":"hello"}}}}"#
        ),
        format!(
            r#"{{"type":"assistant","timestamp":"{mid}","requestId":"r1","message":{{"id":"m1","model":"claude-opus-4-5","usage":{{"input_tokens":100,"output_tokens":20}}}}}}"#
        ),
        format!(
            r#"{{"type":"user","uuid":"u2","timestamp":"{end}","message":{{"role":"user","content":"thanks"}}}}"#
        ),
    ];
    fs::write(
        project.join("11111111-2222-3333-4444-555555555555.jsonl"),
        lines.map(|line| line + "\n").concat(),
    )
    .unwrap();

    let service = service(home.path());
    service.refresh_usage_stats_from_cache().unwrap();
    let result = service.query_usage_activity(7, 7, None).unwrap();

    assert_eq!(result.days.len(), 7);
    let active: u64 = result.days.iter().map(|day| day.turns).sum();
    let tokens: u64 = result.days.iter().map(|day| day.tokens).sum();
    assert_eq!(active, 2);
    assert_eq!(tokens, 120);
    assert_eq!(result.models.len(), 1);
    assert_eq!(result.models[0].model, "claude-opus-4-5");
    assert_eq!(result.models[0].tokens, 120);
    assert_eq!(result.session_count, 1);
    let longest = result.longest_session.expect("longest session");
    assert_eq!(longest.cli_tool, "claude");
    assert_eq!(longest.duration_ms, 20 * 60 * 1000);
}
