use super::{
    detect_in_sessions, extract_session_description, filter_sessions,
    normalize_cross_platform_compare_path, parse_session_file, read_latest_context_usage,
    scan_session_usage, CodexSession,
};
use std::fs;
use tempfile::NamedTempFile;

fn write_session_file(lines: &[&str]) -> std::path::PathBuf {
    let temp_file = NamedTempFile::new().expect("temp file");
    let (_file, path) = temp_file.keep().expect("persist temp file");
    fs::write(&path, lines.join("\n")).expect("write session file");
    path
}

#[test]
fn scan_attributes_token_counts_to_the_active_model_and_counts_user_messages() {
    let path = write_session_file(&[
        r#"{"timestamp":"2026-01-15T10:00:00Z","type":"session_meta","payload":{"id":"s"}}"#,
        r#"{"timestamp":"2026-01-15T10:00:01Z","type":"turn_context","payload":{"model":"gpt-5.5-codex"}}"#,
        r#"{"timestamp":"2026-01-15T10:00:02Z","type":"event_msg","payload":{"type":"user_message","message":"do it"}}"#,
        r#"{"timestamp":"2026-01-15T10:00:03Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>"}]}}"#,
        r#"{"timestamp":"2026-01-15T10:00:04Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":100,"output_tokens":10}}}}"#,
        r#"{"timestamp":"2026-01-15T12:00:00Z","type":"turn_context","payload":{"model":"gpt-6.2-astra"}}"#,
        r#"{"timestamp":"2026-01-15T12:00:01Z","type":"event_msg","payload":{"type":"user_message","message":"again"}}"#,
        r#"{"timestamp":"2026-01-15T12:00:02Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":50,"output_tokens":5}}}}"#,
        "",
    ]);

    let scan = scan_session_usage(&path).expect("scan");
    let models: Vec<_> = scan
        .entries
        .iter()
        .map(|entry| entry.model.as_deref())
        .collect();
    assert_eq!(models, [Some("gpt-5.5-codex"), Some("gpt-6.2-astra")]);
    assert_eq!(scan.turn_dates.len(), 2);
    let span = scan.last_timestamp_ms.unwrap() - scan.first_timestamp_ms.unwrap();
    assert_eq!(span, 2 * 3600 * 1000 + 2000);
}

#[test]
fn extract_session_description_skips_context_payloads() {
    let path = write_session_file(&[
        r#"{"type":"session_meta","payload":{"id":"session-1","cwd":"/tmp/project"}}"#,
        r##"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for /tmp/project"}]}}"##,
        r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"fix the failing codex resume flow"}]}}"#,
    ]);

    let description = extract_session_description(&path);

    assert_eq!(description, "fix the failing codex resume flow");
}

#[test]
fn latest_context_usage_reads_total_and_context_window() {
    let path = write_session_file(&[
        r#"{"type":"session_meta","payload":{"id":"codex-1","cwd":"/tmp/project","model":"gpt-5.6-sol"}}"#,
        r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":139000,"input_tokens":100000,"output_tokens":39000},"model_context_window":353000}}}"#,
        "",
    ]);

    let (observation, _offset) = read_latest_context_usage(&path, 0).expect("context usage");
    let observation = observation.expect("latest observation");
    assert_eq!(observation.total_tokens, Some(139_000));
    assert_eq!(observation.window_tokens, Some(353_000));
    assert_eq!(observation.model.as_deref(), Some("gpt-5.6-sol"));
}

#[test]
fn latest_context_usage_reports_an_invalid_window_candidate() {
    let path = write_session_file(&[
        r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":1000,"input_tokens":900,"output_tokens":100},"model_context_window":"353000"}}}"#,
        "",
    ]);

    let (observation, _offset) = read_latest_context_usage(&path, 0).expect("context usage");
    let observation = observation.expect("latest observation");
    assert_eq!(observation.window_tokens, None);
    assert_eq!(
        observation.window_diagnostic.as_deref(),
        Some("WINDOW_INVALID")
    );
}

#[test]
fn parse_session_file_reads_meta_fields() {
    let path = write_session_file(&[
        r#"{"type":"session_meta","payload":{"id":"session-42","cwd":"/tmp/project"}}"#,
        r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"continue"}]}}"#,
    ]);

    let session = parse_session_file(&path).expect("session metadata");

    assert_eq!(session.id, "session-42");
    assert_eq!(session.project_path, "/tmp/project");
    assert_eq!(session.file_path, path.to_string_lossy());
}

fn mk_session(id: &str, cwd: &str, modified_at: u64) -> CodexSession {
    CodexSession {
        id: id.to_string(),
        project_path: cwd.to_string(),
        modified_at,
        file_path: format!("/fake/{id}.jsonl"),
        description: String::new(),
        account_id: None,
        account_name: None,
    }
}

// after 对应的整秒时间戳：用一个固定基准便于构造 mtime。
fn after_at(secs: u64) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::<chrono::Utc>::from_timestamp(secs as i64, 0).unwrap()
}

#[test]
fn detect_matches_cwd_within_window() {
    let sessions = vec![
        mk_session("other", "/tmp/elsewhere", 1000),
        mk_session("hit", "/tmp/project", 1000),
    ];
    let got = detect_in_sessions(sessions, &["/tmp/project"], after_at(1000)).unwrap();
    assert_eq!(got, Some("hit".to_string()));
}

#[test]
fn detect_skips_rollout_before_after_minus_epsilon() {
    // mtime=997, after=1000 → 比 after-1s(=999) 还早，跳过。
    let sessions = vec![mk_session("old", "/tmp/project", 997)];
    let got = detect_in_sessions(sessions, &["/tmp/project"], after_at(1000)).unwrap();
    assert_eq!(got, None);
}

#[test]
fn detect_epsilon_tolerates_same_second_truncation() {
    // rollout 与 spawn 同秒：mtime 被截成 1000，after 实际带亚秒(用 1000 + 1ms 模拟)。
    // 没有 ε 时 1000 < 1000.001 会误跳；ε=1s 后 after_relaxed=999.001，命中。
    let after = chrono::DateTime::<chrono::Utc>::from_timestamp(1000, 1_000_000).unwrap();
    let sessions = vec![mk_session("samesec", "/tmp/project", 1000)];
    let got = detect_in_sessions(sessions, &["/tmp/project"], after).unwrap();
    assert_eq!(got, Some("samesec".to_string()));
}

#[test]
fn detect_picks_latest_when_multiple_same_cwd() {
    // 并发同 cwd：乱序给入，应取 mtime 最新的。
    let sessions = vec![
        mk_session("older", "/tmp/project", 1000),
        mk_session("newest", "/tmp/project", 1005),
        mk_session("mid", "/tmp/project", 1002),
    ];
    let got = detect_in_sessions(sessions, &["/tmp/project"], after_at(1000)).unwrap();
    assert_eq!(got, Some("newest".to_string()));
}

#[test]
fn detect_normalizes_windows_path_case_and_backslash() {
    // candidate 用 Windows 反斜杠+大写，rollout cwd 用小写正斜杠，应命中。
    let sessions = vec![mk_session("win", "d:/proj/app", 1000)];
    let got = detect_in_sessions(sessions, &["D:\\Proj\\App"], after_at(1000)).unwrap();
    assert_eq!(got, Some("win".to_string()));
}

#[test]
fn normalize_cross_platform_compare_path_cases() {
    let cases = [
        // 盘符 → /mnt/<x>，整体小写
        ("I:\\Proj", "/mnt/i/proj"),
        ("D:/Code/App", "/mnt/d/code/app"),
        // WSL UNC 各变体
        (r"\\wsl.localhost\Ubuntu\mnt\d\cc-book", "/mnt/d/cc-book"),
        (r"\\wsl$\Ubuntu\mnt\i\x", "/mnt/i/x"),
        // 兼容 \\wsl\<distro> 历史写法。
        (r"\\wsl\Ubuntu\mnt\d\x", "/mnt/d/x"),
        // \\?\D:\x 与 \\?\UNC\wsl.localhost\... 扩展前缀须先剥离再归一。
        (r"\\?\D:\x", "/mnt/d/x"),
        (r"\\?\UNC\wsl.localhost\Ubuntu\mnt\d\x", "/mnt/d/x"),
        // POSIX 透传
        ("/mnt/i/x", "/mnt/i/x"),
        // POSIX 大小写敏感，不 lowercase；去尾斜杠。
        ("/home/dev/Repo/", "/home/dev/Repo"),
        // 纯网络共享不转 /mnt，仅保守归一（lowercase + 去尾斜杠）。
        (r"\\server\share\X", "//server/share/x"),
        // C:relative（: 后非分隔符）不当绝对盘符，仅兜底归一。
        ("C:relative", "c:relative"),
        (r"\\wsl.localhost\Ubuntu\mnt\d\foo", "/mnt/d/foo"),
        // 路径中部的 /mnt/ 不是挂载盘，保持大小写。
        ("/home/u/mnt/a/Foo", "/home/u/mnt/a/Foo"),
    ];
    for (input, expected) in cases {
        assert_eq!(
            normalize_cross_platform_compare_path(input),
            expected,
            "input: {input:?}"
        );
    }
    // /mnt/<x>/ 开头的 rollout cwd 也整体小写，才能与盘符候选同键。
    assert_eq!(
        normalize_cross_platform_compare_path("/mnt/d/Foo"),
        normalize_cross_platform_compare_path(r"D:\Foo")
    );
}

#[test]
fn filter_sessions_matches_wsl_rollout_against_windows_project_path() {
    let sessions = vec![
        mk_session("wsl", "/mnt/d/Proj/App", 1000),
        mk_session("other", "/mnt/d/Proj/Other", 1000),
    ];
    let filtered = filter_sessions(sessions, r"D:\proj\app", 10);
    assert_eq!(
        filtered.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        vec!["wsl"]
    );
}

#[test]
fn detect_matches_wsl_posix_cwd_against_windows_candidates() {
    // rollout cwd 是 POSIX；候选给 Windows 盘符 / WSL UNC / POSIX 三种都应命中。
    for cand in [
        "I:\\proj",
        r"\\wsl.localhost\Ubuntu\mnt\i\proj",
        "/mnt/i/proj",
    ] {
        let sessions = vec![mk_session("wslhit", "/mnt/i/proj", 1000)];
        let got = detect_in_sessions(sessions, &[cand], after_at(1000)).unwrap();
        assert_eq!(
            got,
            Some("wslhit".to_string()),
            "candidate {cand} should match POSIX rollout cwd"
        );
    }
}

mod multi_root {
    use super::super::list_all_sessions_in;
    use crate::services::login_account::SessionScanRoot;
    use std::fs;
    use std::path::Path;

    fn write_rollout(root: &Path, id: &str) {
        let dir = root.join("2026").join("01").join("02");
        fs::create_dir_all(&dir).unwrap();
        let meta =
            format!(r#"{{"type":"session_meta","payload":{{"id":"{id}","cwd":"/work/demo"}}}}"#);
        fs::write(dir.join(format!("rollout-{id}.jsonl")), format!("{meta}\n")).unwrap();
    }

    #[test]
    fn lists_default_and_account_sessions_deduped_with_account_tag() {
        let default = tempfile::tempdir().unwrap();
        let account = tempfile::tempdir().unwrap();
        write_rollout(default.path(), "d-1");
        write_rollout(account.path(), "a-1");
        write_rollout(account.path(), "d-1");
        let roots = [
            SessionScanRoot {
                dir: default.path().to_path_buf(),
                account_id: None,
                account_name: None,
            },
            SessionScanRoot {
                dir: account.path().to_path_buf(),
                account_id: Some("acc".to_string()),
                account_name: Some("Work".to_string()),
            },
            SessionScanRoot {
                dir: default.path().join("missing"),
                account_id: Some("gone".to_string()),
                account_name: None,
            },
        ];
        let sessions = list_all_sessions_in(&roots, 10).unwrap();
        let mut ids: Vec<_> = sessions.iter().map(|s| s.id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["a-1", "d-1"]);
        let tagged = sessions.iter().find(|s| s.id == "a-1").unwrap();
        assert_eq!(tagged.account_name.as_deref(), Some("Work"));
        assert_eq!(tagged.account_id.as_deref(), Some("acc"));
    }
}
