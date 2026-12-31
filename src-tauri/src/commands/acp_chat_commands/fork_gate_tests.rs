use super::*;

#[test]
fn a_ready_source_can_always_fork() {
    assert!(check(AcpChatPhase::Ready, "anything", false).is_ok());
}

#[test]
fn mid_turn_fork_needs_opt_in_and_a_verified_engine() {
    for engine in MID_TURN_FORK_ENGINES {
        assert!(check(AcpChatPhase::Generating, engine, true).is_ok());
        let error = check(AcpChatPhase::Generating, engine, false).unwrap_err();
        assert_eq!(error.code(), Some("ACP_FORK_BUSY"));
    }
    let error = check(AcpChatPhase::Generating, "opencode", true).unwrap_err();
    assert_eq!(error.code(), Some("ACP_FORK_BUSY"));
}

#[test]
fn a_source_that_is_not_running_cannot_fork() {
    for phase in [
        AcpChatPhase::Starting,
        AcpChatPhase::Exited,
        AcpChatPhase::Failed,
    ] {
        assert!(check(phase, "claude", true).is_err());
    }
}
