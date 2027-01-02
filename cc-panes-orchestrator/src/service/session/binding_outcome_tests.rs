use super::*;

fn transition(from: SessionStatus, to: SessionStatus) -> StateTransition {
    StateTransition {
        pty_session_id: "s".into(),
        from,
        to,
        turn_seq: 1,
        tool_use_id: None,
        tool_name: None,
        task_binding_id: None,
        trigger_event: "test".into(),
        error_type: None,
        last_message: None,
        interrupted: false,
    }
}

#[test]
fn turn_end_after_work_completes_with_the_reply() {
    let mut t = transition(SessionStatus::Thinking, SessionStatus::Idle);
    t.last_message = Some("done".into());
    assert_eq!(
        outcome_for(&t),
        Some(TurnOutcome::Ended {
            summary: Some("done".into())
        })
    );
}

#[test]
fn interrupted_turn_waits_but_compaction_returning_to_idle_is_ignored() {
    let mut t = transition(SessionStatus::ToolRunning, SessionStatus::Idle);
    t.interrupted = true;
    assert_eq!(outcome_for(&t), Some(TurnOutcome::Interrupted));
    let mut compact = transition(SessionStatus::Compacting, SessionStatus::Idle);
    compact.interrupted = true;
    assert_eq!(outcome_for(&compact), None);
    // 启动后第一次落空闲（Initializing → Idle）不是「一轮结束」。
    assert_eq!(
        outcome_for(&transition(
            SessionStatus::Initializing,
            SessionStatus::Idle
        )),
        None
    );
}

#[test]
fn api_error_fails_and_new_work_resumes() {
    assert_eq!(
        outcome_for(&transition(SessionStatus::Thinking, SessionStatus::Error)),
        Some(TurnOutcome::Failed)
    );
    assert_eq!(
        outcome_for(&transition(SessionStatus::Idle, SessionStatus::Thinking)),
        Some(TurnOutcome::Resumed)
    );
    assert_eq!(
        outcome_for(&transition(
            SessionStatus::Thinking,
            SessionStatus::WaitingInput
        )),
        None
    );
    assert_eq!(
        outcome_for(&transition(SessionStatus::Idle, SessionStatus::Exited)),
        None
    );
}

#[test]
fn live_state_maps_idle_and_error_only() {
    assert_eq!(live_state(SessionStatus::Idle), LiveSessionState::Idle);
    assert_eq!(live_state(SessionStatus::Error), LiveSessionState::Error);
    assert_eq!(live_state(SessionStatus::Thinking), LiveSessionState::Other);
    assert_eq!(
        live_state(SessionStatus::WaitingInput),
        LiveSessionState::Other
    );
}
