//! 锁住用量 / 上下文占用对各 CLI 会话数据的读取行为：根目录及其顺序、解析结果、窗口规则。
//! 只用临时目录，不碰真实的 ~/.claude、~/.codex。来自 #301：期望值在收口前的旧代码上写好并通过。
use super::context::ContextRequest;
use super::scan_roots::collect_scan_roots;
use super::session_files::context_session_roots;
use super::*;
use crate::repository::{Database, HistoryRepository, LaunchRecord};
use crate::services::cli_sessions::{store, RootContext};
use serde_json::json;
use std::fs;
use std::path::Path;

const RESUME: &str = "11111111-2222-3333-4444-555555555555";
const PTY: &str = "pty-contract";

fn service(cli: &str) -> UsageStatsService {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db.clone(),
    ))));
    history
        .add_with_pty_session(
            "project", "project", "/repo", PTY, cli, "local", None, None, None, None, None, None,
            None, None, None, None,
        )
        .unwrap();
    history
        .update_resume_session_with_source_by_pty(PTY, RESUME, "issued")
        .unwrap();
    UsageStatsService::new(Arc::new(UsageStatsRepository::new(db)), history)
}

fn request(service: &UsageStatsService) -> ContextRequest {
    service
        .context_request(PTY, 1)
        .unwrap_or_else(|snapshot| panic!("{snapshot:?}"))
}

fn snapshot(cli: &str, lines: &[serde_json::Value]) -> serde_json::Value {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(format!("{RESUME}.jsonl"));
    let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
    fs::write(&path, body).unwrap();
    let service = service(cli);
    let request = request(&service);
    serde_json::to_value(service.read_context_snapshot(&request, &path, 1)).unwrap()
}

#[test]
fn scan_roots_keep_their_exact_order() {
    let home = tempfile::tempdir().unwrap();
    let legacy = home.path().join(".cache/cc-panes/codex-home/s1/sessions");
    fs::create_dir_all(&legacy).unwrap();
    let found: Vec<(&str, PathBuf)> =
        collect_scan_roots(&RootContext::for_home(home.path()), &[], false)
            .iter()
            .map(|root| (root.scanner.label(), root.path.clone()))
            .collect();
    let at = |path: &str| home.path().join(path);
    assert_eq!(
        found,
        vec![
            ("claude", at(".claude/projects")),
            ("codex", at(".codex/sessions")),
            ("pi", at(".pi/agent/sessions")),
            ("omp", at(".omp/agent/sessions")),
            ("gemini", at(".gemini")),
            ("opencode", at(".local/share/opencode/opencode.db")),
            ("grokbuild", at(".grok/sessions")),
            ("grokbuild", at(".grok/archived_sessions")),
            ("codex", legacy),
        ]
    );
}

#[test]
fn claude_context_counts_input_and_cache_and_keeps_its_own_window() {
    let value = snapshot(
        "claude",
        &[
            json!({"type":"assistant","message":{"id":"m","model":"claude-x","context_window":200_000,
            "usage":{"input_tokens":10,"output_tokens":900,"cache_read_input_tokens":30,"cache_creation_input_tokens":40}}}),
        ],
    );
    assert_eq!(value["usedTokens"], 80);
    assert_eq!(value["effectiveUsedTokens"], 80);
    assert_eq!(value["windowTokens"], 200_000);
    assert_eq!(value["effectiveWindowTokens"], 200_000);
    assert_eq!(value["usageSource"], "claude-jsonl");
    assert_eq!(value["windowSource"], "claude-jsonl");
    assert_eq!(value["model"], "claude-x");
}

#[test]
fn codex_context_subtracts_the_baseline() {
    let usage = json!({"input_tokens":100_000,"cached_input_tokens":0,"output_tokens":39_000,"total_tokens":139_000});
    let value = snapshot(
        "codex",
        &[
            json!({"type":"event_msg","payload":{"type":"token_count","info":{
            "total_token_usage":usage,"last_token_usage":usage,"model_context_window":353_000}}}),
        ],
    );
    assert_eq!(value["usedTokens"], 139_000);
    assert_eq!(value["effectiveUsedTokens"], 127_000);
    assert_eq!(value["windowTokens"], 353_000);
    assert_eq!(value["effectiveWindowTokens"], 341_000);
    assert_eq!(value["usedPercentage"], 37);
    assert_eq!(value["usageSource"], "codex-jsonl");
    assert_eq!(value["windowSource"], "codex-jsonl");
}

#[test]
fn pi_and_omp_share_a_format_but_not_a_source_tag() {
    for cli in ["pi", "omp"] {
        let value = snapshot(
            cli,
            &[
                json!({"type":"session","id":RESUME,"cwd":"/repo"}),
                json!({"type":"message","id":"a","message":{"role":"assistant","model":"m",
                    "usage":{"input":10,"output":5,"cacheRead":30,"cacheWrite":40}}}),
            ],
        );
        assert_eq!(value["usedTokens"], 80, "{cli}: {value}");
        assert_eq!(value["windowTokens"], serde_json::Value::Null);
        assert_eq!(value["usageSource"], format!("{cli}-jsonl"));
        assert_eq!(value["diagnosticCode"], "WINDOW_UNKNOWN");
    }
}

/// 追加的尾部里没有用量行时沿用上一次的观测；文件变短则从头来过。
#[test]
fn context_reads_resume_from_the_cached_offset() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(format!("{RESUME}.jsonl"));
    let usage = format!(
        "{}\n",
        json!({"type":"assistant","message":{"id":"m","usage":{"input_tokens":10}}})
    );
    fs::write(&path, &usage).unwrap();
    let service = service("claude");
    let request = request(&service);
    let first = service.read_context_snapshot(&request, &path, 1);
    assert_eq!(first.used_tokens, Some(10));
    let cached = service.context_file_cache.lock().unwrap()[PTY].byte_offset;
    assert_eq!(cached, usage.len() as u64);

    fs::write(&path, "{}\n").unwrap();
    let shrunk = service.read_context_snapshot(&request, &path, 1);
    assert_eq!(shrunk.used_tokens, None);
}

#[test]
fn clis_without_a_context_reader_report_unsupported() {
    for cli in [
        "gemini",
        "opencode",
        "grok",
        "cursor",
        "none",
        "unknown-cli",
    ] {
        let service = service(cli);
        for code in [
            service.context_usage_for_pty(PTY).diagnostic_code,
            service.session_cost_for_pty(PTY).diagnostic_code,
        ] {
            assert_eq!(code.as_deref(), Some("RUNTIME_UNSUPPORTED"), "{cli}");
        }
    }
}

fn record(runtime: &str, distro: Option<&str>, cwd: &str) -> LaunchRecord {
    let mut record = request(&service("claude")).record;
    record.runtime_kind = runtime.to_string();
    record.wsl_distro = distro.map(str::to_string);
    record.launch_cwd = Some(cwd.to_string());
    record
}

#[test]
fn wsl_context_reads_only_the_home_inside_that_distro() {
    let service = service("claude");
    let record = record("wsl", Some("Ubuntu"), "/home/alice/repo");
    for (cli, tail) in [
        ("claude", ".claude/projects"),
        ("codex", ".codex/sessions"),
        ("pi", ".pi/agent/sessions"),
        ("omp", ".omp/agent/sessions"),
    ] {
        let roots = context_session_roots(&service, cli, &record);
        assert_eq!(roots.len(), 1, "{cli}");
        let path = roots[0].to_string_lossy().replace('\\', "/");
        assert_eq!(path, format!("//wsl$/Ubuntu/home/alice/{tail}"));
    }
    // 没有上下文能力的 CLI 在取目录之前就被拒绝。
    assert!(store("gemini").unwrap().context_reader().is_none());
}

/// 用量行归属工作空间时用的会话 id：各 CLI 从哪里取。
#[test]
fn session_ids_come_from_where_each_cli_stores_them() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, body: &str| {
        let path = dir.path().join(name);
        fs::write(&path, body).unwrap();
        path
    };
    let codex = write(
        "rollout-x.jsonl",
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"codex-id\",\"cwd\":\"/r\"}}\n",
    );
    let broken = write("rollout-y.jsonl", "{}\n");
    let pi = write(
        "p.jsonl",
        "{\"type\":\"session\",\"id\":\"pi-id\",\"cwd\":\"/r\"}\n",
    );
    let id = |cli: &str, path: &Path| {
        store(cli)
            .unwrap()
            .usage_scanner()
            .unwrap()
            .session_id(path)
    };
    assert_eq!(id("claude", &codex).as_deref(), Some("rollout-x"));
    assert_eq!(id("codex", &codex).as_deref(), Some("codex-id"));
    assert_eq!(id("codex", &broken).as_deref(), Some("rollout-y"));
    assert_eq!(id("pi", &pi).as_deref(), Some("pi-id"));
    assert_eq!(id("omp", &pi).as_deref(), Some("pi-id"));
    assert_eq!(id("pi", &broken), None);
    assert_eq!(id("gemini", &pi), None);
    assert_eq!(id("grok", &pi), None);
}
