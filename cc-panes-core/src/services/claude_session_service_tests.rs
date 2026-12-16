use super::{
    extract_session_description, number_field, parse_local_date, parse_session_file,
    read_latest_context_usage, read_session_usage, scan_session_usage,
};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use tempfile::NamedTempFile;

fn write_session_file(lines: &[&str]) -> PathBuf {
    let temp_file = NamedTempFile::new().expect("temp file");
    let (_file, path) = temp_file.keep().expect("persist temp file");
    fs::write(&path, lines.join("\n")).expect("write session file");
    path
}

/// jsonl 追加写：usage 测试需要精确控制每行是否带结尾换行。
fn write_raw_file(content: &str) -> PathBuf {
    let temp_file = NamedTempFile::new().expect("temp file");
    let (_file, path) = temp_file.keep().expect("persist temp file");
    fs::write(&path, content).expect("write raw file");
    path
}

fn usage_line(input: u64, output: u64) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"2026-01-15T12:00:00Z","message":{{"usage":{{"input_tokens":{input},"output_tokens":{output},"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}}}}"#
    )
}

#[test]
fn scan_counts_only_real_user_prompts_and_tracks_model_and_span() {
    let path = write_raw_file(&[
        r#"{"type":"summary","summary":"no timestamp here"}"#,
        r#"{"type":"user","uuid":"u1","timestamp":"2026-01-15T10:00:00Z","message":{"role":"user","content":"first prompt"}}"#,
        // 同一 uuid 重复写入只算一次
        r#"{"type":"user","uuid":"u1","timestamp":"2026-01-15T10:00:00Z","message":{"role":"user","content":"first prompt"}}"#,
        r#"{"type":"assistant","timestamp":"2026-01-15T10:00:05Z","requestId":"r1","message":{"id":"m1","model":"claude-opus-4-5","usage":{"input_tokens":10,"output_tokens":5}}}"#,
        r#"{"type":"user","uuid":"u2","timestamp":"2026-01-15T10:00:06Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
        r#"{"type":"user","uuid":"u3","isMeta":true,"timestamp":"2026-01-15T10:00:07Z","message":{"role":"user","content":"<command-message>meta</command-message>"}}"#,
        r#"{"type":"user","uuid":"u4","timestamp":"2026-01-15T10:00:08Z","message":{"role":"user","content":"<local-command-stdout>done</local-command-stdout>"}}"#,
        r#"{"type":"user","uuid":"u5","timestamp":"2026-01-15T10:00:09Z","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
        r#"{"type":"user","uuid":"u6","timestamp":"2026-01-15T11:30:00Z","message":{"role":"user","content":[{"type":"text","text":"second prompt"}]}}"#,
        r#"{"type":"assistant","timestamp":"2026-01-15T11:30:05Z","requestId":"r2","message":{"id":"m2","model":"<synthetic>","usage":{"input_tokens":3,"output_tokens":0}}}"#,
    ]
    .map(|line| format!("{line}\n"))
    .concat());

    let scan = scan_session_usage(&path).expect("scan");
    assert_eq!(scan.turn_dates.len(), 2, "only u1 and u6 are user prompts");
    assert!(!scan.is_sidechain);
    assert_eq!(scan.entries.len(), 2);
    assert_eq!(scan.entries[0].model.as_deref(), Some("claude-opus-4-5"));
    assert_eq!(scan.entries[1].model, None, "<synthetic> is not a model");
    let span = scan.last_timestamp_ms.unwrap() - scan.first_timestamp_ms.unwrap();
    assert_eq!(span, (90 * 60 + 5) * 1000);
}

#[test]
fn scan_marks_subagent_transcripts_as_sidechain() {
    let path = write_raw_file(concat!(
        r#"{"type":"user","isSidechain":true,"uuid":"a","timestamp":"2026-01-15T10:00:00Z","message":{"role":"user","content":"agent task"}}"#,
        "\n"
    ));
    let scan = scan_session_usage(&path).expect("scan");
    assert!(scan.is_sidechain);
    assert!(scan.turn_dates.is_empty());

    // 旧版把 sidechain 行混写进主会话：仍是主会话，只是 sidechain 提问不计数
    let mixed = write_raw_file(concat!(
        r#"{"type":"user","uuid":"m","timestamp":"2026-01-15T09:00:00Z","message":{"role":"user","content":"main task"}}"#,
        "\n",
        r#"{"type":"user","isSidechain":true,"uuid":"a","timestamp":"2026-01-15T10:00:00Z","message":{"role":"user","content":"agent task"}}"#,
        "\n"
    ));
    let scan = scan_session_usage(&mixed).expect("scan");
    assert!(!scan.is_sidechain);
    assert_eq!(scan.turn_dates.len(), 1);
}

#[test]
fn extract_description_reads_string_content() {
    let path = write_session_file(&[
        r#"{"type":"user","message":{"content":"fix the resume flow for claude sessions"}}"#,
    ]);

    assert_eq!(
        extract_session_description(&path),
        "fix the resume flow for claude sessions"
    );
}

#[test]
fn extract_description_skips_interrupted_plan_and_short() {
    let path = write_session_file(&[
        r#"{"type":"user","message":{"content":"[Request interrupted by user]"}}"#,
        r#"{"type":"user","message":{"content":"Implement the following plan: do stuff"}}"#,
        r#"{"type":"user","message":{"content":"hi"}}"#,
        r#"{"type":"user","message":{"content":"real user question here"}}"#,
    ]);

    assert_eq!(
        extract_session_description(&path),
        "real user question here"
    );
}

#[test]
fn extract_description_skips_progress_data_messages() {
    // 带 data 字段的是 agent 内部 progress 消息，不能当描述。
    let path = write_session_file(&[
        r#"{"type":"user","data":{"step":1},"message":{"content":"internal progress text"}}"#,
        r#"{"type":"assistant","message":{"content":"assistant reply ignored"}}"#,
        r#"{"type":"user","message":{"content":"actual first user message"}}"#,
    ]);

    assert_eq!(
        extract_session_description(&path),
        "actual first user message"
    );
}

#[test]
fn extract_description_reads_array_content_skipping_tool_results() {
    let path = write_session_file(&[
        r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"tool output"},{"type":"text","text":"result for tool_use_id abc123"},{"type":"text","text":"describe the panes layout bug"}]}}"#,
    ]);

    assert_eq!(
        extract_session_description(&path),
        "describe the panes layout bug"
    );
}

#[test]
fn extract_description_truncates_to_80_chars() {
    let long_text = "a".repeat(100);
    let line = format!(r#"{{"type":"user","message":{{"content":"{long_text}"}}}}"#);
    let path = write_session_file(&[&line]);

    let description = extract_session_description(&path);

    assert_eq!(description, format!("{}...", "a".repeat(80)));
}

#[test]
fn extract_description_empty_when_no_user_message() {
    let path = write_session_file(&[
        r#"{"type":"assistant","message":{"content":"only assistant text"}}"#,
        "not valid json at all",
    ]);

    assert_eq!(extract_session_description(&path), "");
}

#[test]
fn parse_session_file_uses_file_stem_as_id() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("session-abc-123.jsonl");
    fs::write(
        &path,
        r#"{"type":"user","message":{"content":"hello from parse test"}}"#,
    )
    .expect("write session file");

    let session = parse_session_file(&path, "D:/proj/app").expect("session");

    assert_eq!(session.id, "session-abc-123");
    assert_eq!(session.project_path, "D:/proj/app");
    assert_eq!(session.file_path, path.to_string_lossy());
    assert!(session.modified_at > 0);
    assert_eq!(session.description, "hello from parse test");
}

#[test]
fn read_session_usage_extracts_claude_token_fields() {
    let line = r#"{"type":"assistant","timestamp":"2026-01-15T12:00:00Z","message":{"usage":{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":30,"cache_creation_input_tokens":40}}}"#;
    let path = write_raw_file(&format!("{line}\n"));

    let (entries, offset) = read_session_usage(&path, 0).expect("usage");

    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry.token_input, 10);
    assert_eq!(entry.token_output, 20);
    assert_eq!(entry.token_cache_read, 30);
    assert_eq!(entry.token_cache_creation, 40);
    // date 走本地时区转换，与实现同一条路径换算出期望值。
    let expected_date = parse_local_date("2026-01-15T12:00:00Z").expect("date");
    assert_eq!(entry.date, expected_date);
    assert_eq!(offset, (line.len() + 1) as u64);
}

#[test]
fn latest_context_usage_keeps_only_the_last_assistant_observation() {
    let path = write_raw_file(concat!(
        r#"{"type":"assistant","message":{"model":"claude-haiku","usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":2,"cache_creation_input_tokens":3}}}"#,
        "\n",
        r#"{"type":"assistant","message":{"model":"claude-sonnet","usage":{"input_tokens":20,"output_tokens":50,"cache_read_input_tokens":4,"cache_creation_input_tokens":6}}}"#,
        "\n",
    ));

    let (observation, _offset) = read_latest_context_usage(&path, 0).expect("context usage");
    let observation = observation.expect("latest observation");
    assert_eq!(observation.usage.token_input, 20);
    assert_eq!(observation.usage.token_cache_read, 4);
    assert_eq!(observation.model.as_deref(), Some("claude-sonnet"));
}

#[test]
fn latest_context_usage_reads_explicit_window_and_ignores_invalid_candidates() {
    let path = write_raw_file(concat!(
        r#"{"type":"assistant","message":{"model":"claude-sonnet","usage":{"input_tokens":20},"context_window_tokens":"200000"}}"#,
        "\n",
        r#"{"type":"assistant","message":{"model":"claude-sonnet","usage":{"input_tokens":30},"max_context_tokens":1000000}}"#,
        "\n",
    ));

    let (observation, _offset) = read_latest_context_usage(&path, 0).expect("context usage");
    let observation = observation.expect("latest observation");
    assert_eq!(observation.usage.token_input, 30);
    assert_eq!(observation.window_tokens, Some(1_000_000));

    let path = write_raw_file(
        r#"{"type":"assistant","message":{"usage":{"input_tokens":30,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0},"context_window":999}}
"#,
    );
    let (observation, _offset) = read_latest_context_usage(&path, 0).expect("context usage");
    let observation = observation.expect("usage");
    assert_eq!(observation.window_tokens, None);
    assert_eq!(
        observation.window_diagnostic.as_deref(),
        Some("WINDOW_INVALID")
    );
}

#[test]
fn latest_context_usage_preserves_a_real_zero_observation() {
    let path = write_raw_file(
        r#"{"type":"assistant","message":{"usage":{"input_tokens":0,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}
"#,
    );
    let (observation, _offset) = read_latest_context_usage(&path, 0).expect("context usage");
    assert!(observation.is_some());
    assert_eq!(observation.expect("observation").usage.token_input, 0);
}

#[test]
fn read_session_usage_filters_missing_or_empty_usage() {
    let content = concat!(
        r#"{"type":"user","message":{"content":"no usage field"}}"#,
        "\n",
        r#"{"type":"assistant","message":{"usage":{"input_tokens":0,"output_tokens":0}}}"#,
        "\n",
        r#"{"type":"assistant","message":{"usage":{"input_tokens":5,"output_tokens":7}}}"#,
        "\n",
    );
    let path = write_raw_file(content);

    let (entries, _offset) = read_session_usage(&path, 0).expect("usage");

    // 无 usage 的行与全零 usage（is_empty）都被过滤，只留最后一条。
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].token_input, 5);
    assert_eq!(entries[0].token_output, 7);
}

#[test]
fn read_session_usage_dedups_repeated_message_id_last_wins() {
    // 同一条 assistant 消息按 content block 拆成多行（同 message.id + requestId、
    // 同 usage）——只计一次；渐进更新（同 key 不同 usage）取最后一行。
    let block = |output: u64| {
        format!(
            r#"{{"type":"assistant","requestId":"req-1","timestamp":"2026-01-15T12:00:00Z","message":{{"id":"msg-1","usage":{{"input_tokens":10,"output_tokens":{output},"cache_read_input_tokens":100,"cache_creation_input_tokens":0}}}}}}"#
        )
    };
    let other = r#"{"type":"assistant","requestId":"req-2","timestamp":"2026-01-15T12:00:00Z","message":{"id":"msg-2","usage":{"input_tokens":1,"output_tokens":2,"cache_read_input_tokens":3,"cache_creation_input_tokens":4}}}"#;
    let content = format!("{}\n{}\n{}\n{other}\n", block(5), block(5), block(9));
    let path = write_raw_file(&content);

    let (entries, _offset) = read_session_usage(&path, 0).expect("usage");

    assert_eq!(entries.len(), 2);
    // msg-1 三行只计一次，且取最后一行的 usage（output=9）
    assert_eq!(entries[0].token_input, 10);
    assert_eq!(entries[0].token_output, 9);
    assert_eq!(entries[0].token_cache_read, 100);
    assert_eq!(entries[1].token_input, 1);
}

#[test]
fn read_session_usage_treats_different_request_ids_as_distinct() {
    // 同 message.id 不同 requestId（重试等场景）是两次真实计费，不去重。
    let line = |request_id: &str| {
        format!(
            r#"{{"type":"assistant","requestId":"{request_id}","timestamp":"2026-01-15T12:00:00Z","message":{{"id":"msg-1","usage":{{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}}}}"#
        )
    };
    let content = format!("{}\n{}\n", line("req-a"), line("req-b"));
    let path = write_raw_file(&content);

    let (entries, _offset) = read_session_usage(&path, 0).expect("usage");

    assert_eq!(entries.len(), 2);
}

#[test]
fn read_session_usage_keeps_lines_without_message_id() {
    // 无 message.id 的行（旧格式）无法去重，按原样逐行累加。
    let content = format!("{}\n{}\n", usage_line(3, 4), usage_line(3, 4));
    let path = write_raw_file(&content);

    let (entries, _offset) = read_session_usage(&path, 0).expect("usage");

    assert_eq!(entries.len(), 2);
}

#[test]
fn read_session_usage_skips_invalid_json_lines() {
    let content = format!("{{broken json\n{}\n", usage_line(3, 4));
    let path = write_raw_file(&content);

    let (entries, offset) = read_session_usage(&path, 0).expect("usage");

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].token_input, 3);
    assert_eq!(offset, content.len() as u64);
}

#[test]
fn read_session_usage_stops_before_trailing_partial_line() {
    // 最后一行没有 \n（写入中途），不能消费，offset 停在它之前。
    let complete = usage_line(1, 2);
    let content = format!("{complete}\n{{\"type\":\"assis");
    let path = write_raw_file(&content);

    let (entries, offset) = read_session_usage(&path, 0).expect("usage");

    assert_eq!(entries.len(), 1);
    assert_eq!(offset, (complete.len() + 1) as u64);
}

#[test]
fn read_session_usage_resumes_from_offset() {
    let first = usage_line(1, 1);
    let path = write_raw_file(&format!("{first}\n"));
    let (_entries, offset) = read_session_usage(&path, 0).expect("first pass");

    // 模拟增量写入：追加一条新 usage 行后从上次 offset 续读。
    let second = usage_line(9, 9);
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("open for append");
    writeln!(file, "{second}").expect("append line");

    let (entries, new_offset) = read_session_usage(&path, offset).expect("second pass");

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].token_input, 9);
    assert_eq!(new_offset, offset + (second.len() + 1) as u64);
}

#[test]
fn read_session_usage_clamps_offset_beyond_len() {
    let content = format!("{}\n", usage_line(1, 2));
    let path = write_raw_file(&content);

    let (entries, offset) = read_session_usage(&path, 999_999).expect("usage");

    assert!(entries.is_empty());
    assert_eq!(offset, content.len() as u64);
}

#[test]
fn number_field_fallback_and_parse_local_date() {
    let value = serde_json::json!({"prompt_tokens": 12});
    assert_eq!(number_field(&value, &["input_tokens", "prompt_tokens"]), 12);
    assert_eq!(number_field(&value, &["missing"]), 0);

    assert!(parse_local_date("not a timestamp").is_none());
    let date = parse_local_date("2026-01-15T12:00:00+08:00").expect("valid rfc3339");
    assert_eq!(date.len(), 10);
    assert_eq!(&date[4..5], "-");
    assert_eq!(&date[7..8], "-");
}

mod multi_root {
    use super::super::{list_all_sessions_in, list_sessions_in};
    use crate::services::login_account::SessionScanRoot;
    use crate::utils::claude_path::encode_claude_project_path;
    use std::fs;
    use std::path::Path;

    fn root(dir: &Path, account: Option<&str>) -> SessionScanRoot {
        SessionScanRoot {
            dir: dir.to_path_buf(),
            account_id: account.map(|a| format!("id-{a}")),
            account_name: account.map(str::to_string),
        }
    }

    fn write_session(projects: &Path, project_dir: &str, id: &str, text: &str) {
        let dir = projects.join(project_dir);
        fs::create_dir_all(&dir).unwrap();
        let line = format!(r#"{{"type":"user","message":{{"content":"{text}"}}}}"#);
        fs::write(dir.join(format!("{id}.jsonl")), line).unwrap();
    }

    #[test]
    fn lists_sessions_from_default_and_account_roots_with_account_tag() {
        let default = tempfile::tempdir().unwrap();
        let account = tempfile::tempdir().unwrap();
        let project = "/work/demo";
        let encoded = encode_claude_project_path(project);
        write_session(default.path(), &encoded, "s-default", "hello from default");
        write_session(account.path(), &encoded, "s-account", "hello from account");
        write_session(
            account.path(),
            "other-project",
            "s-other",
            "unrelated session",
        );
        let roots = [
            root(default.path(), None),
            root(account.path(), Some("Work")),
        ];

        let sessions = list_sessions_in(&roots, project, 10).unwrap();
        let mut ids: Vec<_> = sessions.iter().map(|s| s.id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["s-account", "s-default"]);
        let tagged = sessions.iter().find(|s| s.id == "s-account").unwrap();
        assert_eq!(tagged.account_name.as_deref(), Some("Work"));
        assert_eq!(tagged.account_id.as_deref(), Some("id-Work"));
        let untagged = sessions.iter().find(|s| s.id == "s-default").unwrap();
        assert!(untagged.account_name.is_none());

        let all = list_all_sessions_in(&roots, 10).unwrap();
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn dedupes_by_session_id_and_skips_missing_roots() {
        let default = tempfile::tempdir().unwrap();
        let account = tempfile::tempdir().unwrap();
        write_session(default.path(), "p", "same-id", "first copy here");
        write_session(account.path(), "p", "same-id", "second copy here");
        let missing = default.path().join("does-not-exist");
        let roots = [
            root(default.path(), None),
            root(account.path(), Some("Work")),
            root(&missing, Some("Gone")),
        ];
        let all = list_all_sessions_in(&roots, 10).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, "same-id");
    }
}
