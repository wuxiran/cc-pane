use super::*;
use cc_panes_core::models::{CreateSessionRequest, TerminalReplaySnapshot};
use cc_panes_core::services::terminal_service::SessionOutput;
use cc_panes_core::services::SessionStatusInfo;
use cc_panes_core::utils::AppError;

const DIALOG: &str = "Would you like to run the following command?\n› 1. Yes, proceed (y)";

struct Screen {
    status: Option<SessionStatus>,
    text: &'static str,
}

impl TerminalBackend for Screen {
    fn create_session(&self, _: CreateSessionRequest) -> AppResult<String> {
        Err(AppError::from("unused"))
    }
    fn write(&self, _: &str, _: &str) -> AppResult<()> {
        panic!("a reminder must not type into the session")
    }
    fn submit_text_to_session(&self, _: &str, _: &str) -> AppResult<()> {
        panic!("a reminder must not type into the session")
    }
    fn resize(&self, _: &str, _: u16, _: u16) -> AppResult<()> {
        Ok(())
    }
    fn kill(&self, _: &str) -> AppResult<()> {
        Ok(())
    }
    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
        Ok(Vec::new())
    }
    fn get_session_status(&self, session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
        Ok(self.status.map(|status| {
            serde_json::from_value(serde_json::json!({
                "sessionId": session_id,
                "status": status,
                "lastOutputAt": 0,
                "updatedAt": 0,
            }))
            .expect("status")
        }))
    }
    fn get_session_output(&self, session_id: &str, _: usize) -> AppResult<SessionOutput> {
        Ok(SessionOutput {
            exited: None,
            retained: None,
            session_id: session_id.to_string(),
            lines: self.text.lines().map(str::to_string).collect(),
        })
    }
    fn get_session_replay_snapshot(&self, _: &str) -> AppResult<Option<TerminalReplaySnapshot>> {
        Ok(None)
    }
}

fn waits(kind: &str, status: Option<SessionStatus>, text: &'static str) -> bool {
    let card = PopupCard {
        id: "n1".into(),
        session_id: "s1".into(),
        category: PopupCategory::Waiting,
        kind: kind.into(),
        title: "t".into(),
        body: None,
        timestamp: 1,
        duration_ms: None,
        input_placeholder: None,
    };
    still_waiting(&Screen { status, text }, &card).expect("query")
}

#[test]
fn approvals_come_back_only_while_the_session_still_waits() {
    let kind = "waiting_input";
    assert!(waits(kind, Some(SessionStatus::WaitingInput), ""));
    assert!(waits(kind, Some(SessionStatus::ToolRunning), DIALOG));
    for status in [
        SessionStatus::Idle,
        SessionStatus::Thinking,
        SessionStatus::ToolRunning,
        SessionStatus::Exited,
    ] {
        assert!(!waits(kind, Some(status), "working"), "{status:?}");
    }
    assert!(!waits(kind, None, DIALOG));
}

#[test]
fn a_question_from_the_ai_waits_while_the_session_is_idle() {
    let kind = "question";
    assert!(waits(kind, Some(SessionStatus::Idle), "done"));
    assert!(!waits(kind, Some(SessionStatus::Thinking), "working"));
    assert!(!waits(kind, Some(SessionStatus::Exited), "bye"));
    assert!(!waits(kind, None, ""));
}
