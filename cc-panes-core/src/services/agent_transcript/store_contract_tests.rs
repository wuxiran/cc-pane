//! 锁住对话记录读取的支持范围与错误文案（文案会显示给用户）。
//! 来自 #301：期望值在收口前的旧代码上写好并通过，有意改动的地方在该条测试里注明。
use super::*;
use crate::services::workbench::digest::last_assistant_in_lines;

fn read(cli: &str, id: &str) -> (Option<AgentTranscriptErrorCode>, String) {
    let result = read_agent_transcript(ReadAgentTranscriptParams {
        cli_tool: cli.into(),
        resume_session_id: id.into(),
        cwd: None,
        limit: None,
        offset_from_end: None,
        before_message_id: None,
    });
    (result.error_code, result.error_message.unwrap_or_default())
}

#[test]
fn error_codes_and_messages_stay_per_cli() {
    use AgentTranscriptErrorCode::*;
    let empty = tempfile::tempdir().unwrap();
    let missing = "00000000-dead-beef-0000-000000000000";
    for (cli, id, code, message) in [
        (
            "claude",
            " ",
            InvalidSessionId,
            "resumeSessionId is empty".to_string(),
        ),
        (
            "claude",
            "../x",
            InvalidSessionId,
            "invalid session id".to_string(),
        ),
        (
            "codex",
            "../x",
            InvalidSessionId,
            "invalid session id".to_string(),
        ),
        (
            "grok",
            "../x",
            InvalidSessionId,
            "invalid Grok session id".to_string(),
        ),
        (
            " Claude ",
            "../x",
            InvalidSessionId,
            "invalid session id".to_string(),
        ),
        (
            "grok",
            missing,
            NotFound,
            format!("no Grok chat_history.jsonl for session {missing}"),
        ),
        (
            "none",
            missing,
            UnsupportedCli,
            "shell sessions have no agent transcript".to_string(),
        ),
        (
            "pi",
            missing,
            UnsupportedCli,
            "unsupported cliTool: pi".to_string(),
        ),
        (
            "opencode",
            missing,
            UnsupportedCli,
            "unsupported cliTool: opencode".to_string(),
        ),
    ] {
        let found = super::tests::with_grok_home(empty.path(), || read(cli, id));
        assert_eq!(found, (Some(code), message), "{cli} {id}");
    }
}

/// Claude / Codex 的「找不到」直接断言文案：走读取接口会去翻用户真实的会话目录。
#[test]
fn not_found_messages_name_the_cli() {
    let missing = "00000000-dead-beef-0000-000000000000";
    for cli in ["claude", "codex"] {
        assert_eq!(
            transcript_reader(cli)
                .unwrap()
                .not_found_message(cli, missing),
            format!("no {cli} transcript for session {missing}")
        );
    }
}

#[test]
fn export_errors_stay_per_cli() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("out.jsonl");
    let missing = "00000000-dead-beef-0000-000000000000";
    let export = |cli: &str, id: &str| export_agent_transcript(cli, id, None, &dest).unwrap_err();
    assert_eq!(export("gemini", missing), "unsupported cliTool: gemini");
    assert_eq!(export("none", missing), "unsupported cliTool: none");
    assert_eq!(export("gemini", "../x"), "invalid session id");
    assert_eq!(
        super::tests::with_grok_home(dir.path(), || export("grok", missing)),
        format!("no grok transcript for session {missing}")
    );
}

/// 有意改动（#302）：「最后一条回复」也读 Grok。旧代码能看、能导出 Grok 记录，
/// 唯独这里找不到文件、也不会解码它。没有记录读取能力的 CLI 仍然取不到。
#[test]
fn last_reply_lookup_covers_every_cli_with_a_transcript_reader() {
    let dir = tempfile::tempdir().unwrap();
    let sid = "cccccccc-bbbb-cccc-dddd-eeeeeeeeeeee";
    let session = dir.path().join("sessions/g").join(sid);
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(session.join(GROK_CHAT_HISTORY_FILE), "{}\n").unwrap();
    super::tests::with_grok_home(dir.path(), || {
        assert_eq!(
            native_transcript_file("grok", sid),
            Some(session.join(GROK_CHAT_HISTORY_FILE))
        );
    });
    assert!(native_transcript_file("pi", sid).is_none());
}

/// 没有专门解码器的 CLI 按 Claude 的行格式试读（已有行为）。
/// 有意改动（#302）：Grok 用自己的格式解码，旧代码按 Claude 格式读，得到 `None`。
#[test]
fn digest_falls_back_to_the_claude_line_format() {
    let claude = r#"{"type":"assistant","message":{"content":"答"}}"#;
    let codex = r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"C"}]}}"#;
    let grok = r#"{"type":"assistant","id":"a","content":"G"}"#;
    let last = |cli: &str, line: &str| last_assistant_in_lines(cli, &[line]);
    assert_eq!(last("claude", claude).as_deref(), Some("答"));
    assert_eq!(last("some-other-cli", claude).as_deref(), Some("答"));
    assert_eq!(last("grok", grok).as_deref(), Some("G"));
    assert_eq!(last("grok", claude), None);
    assert_eq!(last("codex", codex).as_deref(), Some("C"));
    assert_eq!(last("codex", claude), None);
}
