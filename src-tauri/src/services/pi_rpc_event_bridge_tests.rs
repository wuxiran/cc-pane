use super::{
    task_outcome_from_agent_end, terminal_snapshot_event, PI_RPC_SESSION_FINISHED_EVENT,
    PI_RPC_SUMMARY_MAX_CHARS,
};
use crate::models::task_binding::TaskBindingStatus;
use crate::services::{PiRpcSessionPhase, PiRpcSessionSnapshot};
use serde_json::json;

#[test]
fn terminal_snapshot_replays_a_missed_process_finished_event() {
    let snapshot = PiRpcSessionSnapshot {
        rpc_session_id: "rpc-finished-before-subscribe".to_string(),
        phase: PiRpcSessionPhase::Failed,
        pi_session_id: None,
        session_file: None,
        message_count: None,
        exit_code: Some(23),
        error: Some("Pi exited".to_string()),
    };

    let event = terminal_snapshot_event(&snapshot).expect("terminal snapshot event");

    assert_eq!(event.rpc_session_id, snapshot.rpc_session_id);
    assert_eq!(event.payload["type"], PI_RPC_SESSION_FINISHED_EVENT);
    assert_eq!(event.payload["phase"], "failed");
    assert_eq!(event.payload["exitCode"], 23);
}

#[test]
fn active_snapshot_does_not_synthesize_a_process_finished_event() {
    let snapshot = PiRpcSessionSnapshot {
        rpc_session_id: "rpc-still-running".to_string(),
        phase: PiRpcSessionPhase::Running,
        pi_session_id: None,
        session_file: None,
        message_count: None,
        exit_code: None,
        error: None,
    };

    assert!(terminal_snapshot_event(&snapshot).is_none());
}

#[test]
fn persists_the_final_assistant_text_after_a_settled_run() {
    let outcome = task_outcome_from_agent_end(&json!({
        "type": "agent_end",
        "messages": [
            {"role": "user", "content": "implement it"},
            {"role": "assistant", "stopReason": "stop", "content": [
                {"type": "thinking", "thinking": "hidden"},
                {"type": "text", "text": "Implemented the change."}
            ]}
        ]
    }))
    .expect("agent outcome");

    assert_eq!(outcome.status, TaskBindingStatus::Completed);
    assert_eq!(outcome.summary, "Implemented the change.");
}

#[test]
fn maps_terminal_agent_errors_to_failed_bindings() {
    let outcome = task_outcome_from_agent_end(&json!({
        "type": "agent_end",
        "messages": [{
            "role": "assistant",
            "stopReason": "error",
            "content": "Provider rejected the request"
        }]
    }))
    .expect("agent outcome");

    assert_eq!(outcome.status, TaskBindingStatus::Failed);
    assert_eq!(outcome.summary, "Pi error: Provider rejected the request");
}

#[test]
fn bounds_a_large_assistant_summary_before_persistence() {
    let outcome = task_outcome_from_agent_end(&json!({
        "type": "agent_end",
        "messages": [{
            "role": "assistant",
            "content": "x".repeat(PI_RPC_SUMMARY_MAX_CHARS + 1)
        }]
    }))
    .expect("agent outcome");

    assert_eq!(
        outcome.summary.chars().count(),
        PI_RPC_SUMMARY_MAX_CHARS + 3
    );
    assert!(outcome.summary.ends_with("..."));
}
