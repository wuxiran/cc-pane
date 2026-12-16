use super::*;

#[test]
fn mcp_cursor_bridge_params_parse_and_reject_unknown_action() {
    let params: McpCursorBridgeParams = serde_json::from_value(serde_json::json!({
        "action": "do",
        "projectPath": "D:/repo",
        "task": "fix it",
        "sessionMode": "continue",
        "readOnly": true
    }))
    .expect("cursor_bridge params should parse");
    assert_eq!(params.action, "do");
    assert_eq!(params.session_mode.as_deref(), Some("continue"));
    assert_eq!(
        parse_cursor_bridge_action("context").unwrap(),
        CursorBridgeAction::Context
    );
    assert!(parse_cursor_bridge_action("explode").is_err());
    assert!(parse_cursor_bridge_session_action(None).is_err());
    assert!(parse_cursor_bridge_session_action(Some("abandon")).is_ok());
    // context 默认阻塞取证据；wait/timeoutMs 可选
    let context: McpCursorBridgeParams = serde_json::from_value(serde_json::json!({
        "action": "context",
        "query": "who owns pane state",
        "wait": false,
        "timeoutMs": 5000
    }))
    .unwrap();
    assert_eq!(context.wait, Some(false));
    assert_eq!(context.timeout_ms, Some(5000));
}

fn cursor_bridge_plan(
    resume_chat_id: Option<&str>,
    replay: bool,
) -> cc_panes_core::models::CursorBridgeTurnPlan {
    cc_panes_core::models::CursorBridgeTurnPlan {
        session_id: Some("cbrs-1".to_string()),
        task_id: "cbrt-1".to_string(),
        prompt: "do it".to_string(),
        print: false,
        read_only: true,
        resume_chat_id: resume_chat_id.map(str::to_string),
        model_id: None,
        effort: None,
        replay,
        workspace: "D:/repo".to_string(),
        runtime_kind: None,
    }
}

#[test]
fn cursor_bridge_do_routes_replay_before_anything_else() {
    let plan = cursor_bridge_plan(Some("chat-1"), true);
    assert_eq!(
        route_cursor_bridge_do(
            CursorBridgeSessionMode::Continue,
            &plan,
            Some("pty-1"),
            true
        ),
        CursorBridgeDoRoute::Replay
    );
}

#[test]
fn cursor_bridge_do_continue_without_resume_id_needs_live_pty() {
    let plan = cursor_bridge_plan(None, false);
    // 既没 resumeChatId 也没活 PTY → 标 needsAttention，不盲目重启
    assert_eq!(
        route_cursor_bridge_do(CursorBridgeSessionMode::Continue, &plan, None, false),
        CursorBridgeDoRoute::NeedsAttention
    );
    assert_eq!(
        route_cursor_bridge_do(
            CursorBridgeSessionMode::Continue,
            &plan,
            Some("pty-1"),
            false
        ),
        CursorBridgeDoRoute::NeedsAttention
    );
    // 活 PTY 在，直接往里 submit
    assert_eq!(
        route_cursor_bridge_do(
            CursorBridgeSessionMode::Continue,
            &plan,
            Some("pty-1"),
            true
        ),
        CursorBridgeDoRoute::SubmitToLivePty("pty-1".to_string())
    );
}

#[test]
fn cursor_bridge_do_continue_with_resume_id_relaunches_when_pty_dead() {
    let plan = cursor_bridge_plan(Some("chat-1"), false);
    assert_eq!(
        route_cursor_bridge_do(
            CursorBridgeSessionMode::Continue,
            &plan,
            Some("pty-1"),
            false
        ),
        CursorBridgeDoRoute::Launch { allow_resume: true }
    );
    // PTY 还活着优先 submit，不开第二个进程
    assert_eq!(
        route_cursor_bridge_do(
            CursorBridgeSessionMode::Continue,
            &plan,
            Some("pty-1"),
            true
        ),
        CursorBridgeDoRoute::SubmitToLivePty("pty-1".to_string())
    );
}

#[test]
fn cursor_bridge_do_create_and_isolated_launch_fresh() {
    let plan = cursor_bridge_plan(None, false);
    assert_eq!(
        route_cursor_bridge_do(CursorBridgeSessionMode::Create, &plan, None, false),
        CursorBridgeDoRoute::Launch {
            allow_resume: false
        }
    );
    assert_eq!(
        route_cursor_bridge_do(CursorBridgeSessionMode::Isolated, &plan, None, false),
        CursorBridgeDoRoute::Launch {
            allow_resume: false
        }
    );
}

#[test]
fn cursor_bridge_context_merge_extracts_cce_block_and_flags_structure() {
    let mut receipt = serde_json::json!({ "action": "context", "ptySessionId": "pty-1" });
    let wait = Ok(WaitForSessionResult {
        satisfied: true,
        final_status: SessionStatus::Exited,
        blocked_reason: None,
        waited_ms: 1200,
        turn_seq: 3,
    });
    let buffer = "$ cursor-agent -p ...\nSure, here is what I found.\n\nCCE_SEARCH_RESULT\nintent: pane state owner\nevidence:\n- web/stores/usePanesStore.ts:1-20 | usePanesStore | owner | source-read\ngaps: none\nconfidence: high\n".to_string();
    merge_cursor_bridge_context_result(&mut receipt, wait, Ok(buffer));
    assert_eq!(receipt["complete"], serde_json::json!(true));
    assert_eq!(receipt["wait"]["satisfied"], serde_json::json!(true));
    assert_eq!(receipt["evidence"]["structured"], serde_json::json!(true));
    let text = receipt["evidence"]["text"].as_str().unwrap();
    assert!(text.starts_with("CCE_SEARCH_RESULT"));
    assert!(!text.contains("Sure, here is what I found"));
    assert!(text.contains("usePanesStore.ts:1-20"));
}

#[test]
fn cursor_bridge_context_merge_keeps_raw_buffer_when_marker_missing_or_timed_out() {
    let mut receipt = serde_json::json!({ "action": "context", "ptySessionId": "pty-1" });
    let wait = Ok(WaitForSessionResult {
        satisfied: false,
        final_status: SessionStatus::Thinking,
        blocked_reason: None,
        waited_ms: 180_000,
        turn_seq: 9,
    });
    merge_cursor_bridge_context_result(
        &mut receipt,
        wait,
        Ok("still thinking about it".to_string()),
    );
    assert_eq!(receipt["complete"], serde_json::json!(false));
    assert_eq!(receipt["evidence"]["structured"], serde_json::json!(false));
    assert_eq!(
        receipt["evidence"]["text"],
        serde_json::json!("still thinking about it")
    );

    let mut failed = serde_json::json!({ "action": "context" });
    merge_cursor_bridge_context_result(
        &mut failed,
        Err("broadcast closed".to_string()),
        Err("session gone".to_string()),
    );
    assert_eq!(failed["complete"], serde_json::json!(false));
    assert_eq!(
        failed["wait"]["error"],
        serde_json::json!("broadcast closed")
    );
    assert_eq!(
        failed["evidence"]["error"],
        serde_json::json!("session gone")
    );
}
