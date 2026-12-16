use super::*;
use crate::models::TranscriptRole;
use std::fs;
use std::sync::Mutex;
use tempfile::tempdir;

/// GROK_HOME 进程级 env，并行测会互踩。
static GROK_HOME_LOCK: Mutex<()> = Mutex::new(());

pub(super) fn with_grok_home<T>(home: &std::path::Path, f: impl FnOnce() -> T) -> T {
    let _guard = GROK_HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev = std::env::var_os("GROK_HOME");
    std::env::set_var("GROK_HOME", home);
    let out = f();
    match prev {
        Some(v) => std::env::set_var("GROK_HOME", v),
        None => std::env::remove_var("GROK_HOME"),
    }
    out
}

#[test]
fn read_agent_transcript_grok_end_to_end() {
    let dir = tempdir().unwrap();
    let grok_home = dir.path().join("grok-home");
    let sessions = grok_home.join("sessions");
    let cwd = r"D:\proj";
    let encoded = encode_uri_component(cwd);
    let sid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let sess = sessions.join(&encoded).join(sid);
    fs::create_dir_all(&sess).unwrap();
    let body = r#"
{"type":"user","id":"b1","content":"<user_info>\nx\n</user_info>"}
{"type":"user","id":"u1","content":"<user_query>\nplan step 1\n</user_query>"}
{"type":"assistant","id":"a1","content":"long plan body"}
{"type":"user","id":"u2","content":"<user_query>\nmore\n</user_query>"}
{"type":"assistant","id":"a2","content":"ok"}
"#;
    fs::write(sess.join(GROK_CHAT_HISTORY_FILE), body).unwrap();

    let result = with_grok_home(&grok_home, || {
        read_agent_transcript(ReadAgentTranscriptParams {
            cli_tool: "grok".into(),
            resume_session_id: sid.into(),
            cwd: Some(cwd.into()),
            limit: Some(10),
            offset_from_end: None,
            before_message_id: None,
        })
    });

    assert!(
        result.error_code.is_none(),
        "err={:?}",
        result.error_message
    );
    assert_eq!(result.messages.len(), 4); // bootstrap skipped
    assert_eq!(result.messages[0].role, TranscriptRole::User);
    assert_eq!(result.messages[0].text, "plan step 1");
    assert_eq!(result.total_estimate, Some(4));
}

#[test]
fn unsupported_cli_returns_code() {
    let result = read_agent_transcript(ReadAgentTranscriptParams {
        cli_tool: "gemini".into(),
        resume_session_id: "x".into(),
        cwd: None,
        limit: None,
        offset_from_end: None,
        before_message_id: None,
    });
    assert_eq!(
        result.error_code,
        Some(AgentTranscriptErrorCode::UnsupportedCli)
    );
}

#[test]
fn claude_rejects_session_ids_that_could_escape_the_projects_dir() {
    let result = read_agent_transcript(ReadAgentTranscriptParams {
        cli_tool: "claude".into(),
        resume_session_id: "../../secret".into(),
        cwd: None,
        limit: None,
        offset_from_end: None,
        before_message_id: None,
    });
    assert_eq!(
        result.error_code,
        Some(AgentTranscriptErrorCode::InvalidSessionId)
    );
    let dest = tempdir().unwrap();
    assert!(export_agent_transcript(
        "claude",
        "../../secret",
        None,
        &dest.path().join("out.jsonl")
    )
    .is_err());
}

#[test]
fn claude_transcript_reads_and_exports_from_config_dir() {
    let _guard = GROK_HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempdir().unwrap();
    let project = dir.path().join("config/projects/-work");
    fs::create_dir_all(&project).unwrap();
    let sid = "11111111-2222-3333-4444-555555555555";
    let body = r#"{"type":"user","uuid":"u","message":{"content":"你好"}}"#;
    fs::write(project.join(format!("{sid}.jsonl")), body).unwrap();

    let prev = std::env::var_os("CLAUDE_CONFIG_DIR");
    std::env::set_var("CLAUDE_CONFIG_DIR", dir.path().join("config"));
    let result = read_agent_transcript(ReadAgentTranscriptParams {
        cli_tool: "claude".into(),
        resume_session_id: sid.into(),
        cwd: None,
        limit: None,
        offset_from_end: None,
        before_message_id: None,
    });
    let dest = dir.path().join("out.jsonl");
    let exported = export_agent_transcript("claude", sid, None, &dest);
    // 记录目录外、但用 `..` 能拼到的文件（「读取最后回复」走的就是 native_transcript_file）。
    fs::write(dir.path().join("config/outside.jsonl"), body).unwrap();
    let found = native_transcript_file("claude", sid);
    let escaped = [
        "../../outside",
        "..",
        "a/b",
        r"a\b",
        r"..\..\outside",
        " ",
        "",
    ]
    .map(|id| ["claude", "codex", "grok"].map(|cli| native_transcript_file(cli, id)));
    match prev {
        Some(v) => std::env::set_var("CLAUDE_CONFIG_DIR", v),
        None => std::env::remove_var("CLAUDE_CONFIG_DIR"),
    }

    assert_eq!(found, Some(project.join(format!("{sid}.jsonl"))));
    assert!(escaped.iter().flatten().all(Option::is_none), "{escaped:?}");
    assert_eq!(result.error_code, None);
    assert_eq!(result.messages.len(), 1);
    assert_eq!(result.messages[0].text, "你好");
    assert_eq!(exported.unwrap(), body.len() as u64);
    assert_eq!(fs::read_to_string(dest).unwrap(), body);
}

#[test]
fn limit_takes_tail() {
    let dir = tempdir().unwrap();
    let grok_home = dir.path().join("g");
    let sessions = grok_home.join("sessions");
    let sid = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
    let group = sessions.join("g1");
    let sess = group.join(sid);
    fs::create_dir_all(&sess).unwrap();
    let mut body = String::new();
    for i in 0..10 {
        body.push_str(&format!(
            r#"{{"type":"user","id":"u{i}","content":"<user_query>m{i}</user_query>"}}"#
        ));
        body.push('\n');
    }
    fs::write(sess.join(GROK_CHAT_HISTORY_FILE), body).unwrap();

    let result = with_grok_home(&grok_home, || {
        read_agent_transcript(ReadAgentTranscriptParams {
            cli_tool: "grok".into(),
            resume_session_id: sid.into(),
            cwd: None, // force scan
            limit: Some(3),
            offset_from_end: Some(0),
            before_message_id: None,
        })
    });

    assert!(result.error_code.is_none(), "{:?}", result.error_message);
    assert_eq!(result.messages.len(), 3);
    assert_eq!(result.messages[0].text, "m7");
    assert_eq!(result.messages[2].text, "m9");
    assert!(result.truncated);
    assert_eq!(result.total_estimate, Some(10));
}
