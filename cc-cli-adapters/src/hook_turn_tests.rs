use super::HookInfo;
use crate::CliToolRegistry;
use serde_json::json;

fn read(cli: &str, payload: serde_json::Value) -> HookInfo {
    let registry = CliToolRegistry::with_builtin_adapters();
    registry.get(cli).unwrap().decode_hook(&payload)
}

#[test]
fn each_cli_reads_its_own_field_names() {
    let snake = json!({
        "prompt": " 修一下 ", "prompt_id": "p1", "transcript_path": "/t.jsonl",
        "last_assistant_message": "已修好",
    });
    let full = HookInfo {
        prompt: Some("修一下".into()),
        prompt_id: Some("p1".into()),
        transcript_path: Some("/t.jsonl".into()),
        last_reply: Some("已修好".into()),
        ..HookInfo::default()
    };
    assert_eq!(read("claude", snake.clone()), full);
    // 其余 CLI 的转录不写来源，给了 id 只会白等
    let without_id = HookInfo {
        prompt_id: None,
        ..full
    };
    assert_eq!(read("codex", snake.clone()), without_id);
    assert_eq!(read("grok", snake.clone()), without_id);
    assert_eq!(
        read("grok", json!({ "lastAssistantMessage": "done" })).last_reply,
        Some("done".into())
    );
    // 没有声明的 CLI 一律为空，不猜字段名
    assert_eq!(read("gemini", snake), HookInfo::default());
    assert_eq!(
        read("claude", json!({ "last_assistant_message": "  " })),
        HookInfo::default()
    );
}

#[test]
fn tool_fields_are_decoded_by_the_adapter() {
    let payload = json!({
        "tool_name": "Edit", "tool_use_id": "tu-1", "error_type": "rate_limit",
        "tool_input": { "file_path": "/tmp/a-very-long-file-name-that-will-be-trimmed.rs" },
    });
    for cli in ["claude", "codex", "grok"] {
        let info = read(cli, payload.clone());
        assert_eq!(info.tool_name.as_deref(), Some("Edit"), "{cli}");
        assert_eq!(info.tool_use_id.as_deref(), Some("tu-1"));
        assert_eq!(info.error_type.as_deref(), Some("rate_limit"));
        assert_eq!(
            info.tool_summary.as_deref(),
            Some("/tmp/a-very-long-file-name-that-will-be-")
        );
    }
    // 自家插件的字段名是 `tool`
    assert_eq!(
        read("opencode", json!({ "tool": "bash" }))
            .tool_name
            .as_deref(),
        Some("bash")
    );
    assert_eq!(read("gemini", payload), HookInfo::default());
}

/// Claude Code 的 StopFailure（API 错误收尾）：种类在 `error`，错误原文在 `last_assistant_message`。
/// 实测 claude 2.1.353 对 403「account bound to this session is unavailable」的载荷。
#[test]
fn claude_stop_failure_payload_yields_error_type_and_text() {
    let info = read(
        "claude",
        json!({
            "hook_event_name": "StopFailure",
            "error": "authentication_failed",
            "last_assistant_message": "API Error: 403 the account bound to this session is unavailable",
        }),
    );
    assert_eq!(info.error_type.as_deref(), Some("authentication_failed"));
    assert_eq!(
        info.last_reply.as_deref(),
        Some("API Error: 403 the account bound to this session is unavailable")
    );
}
