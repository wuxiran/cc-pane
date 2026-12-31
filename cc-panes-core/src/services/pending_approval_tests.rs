use super::*;

fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

#[test]
fn codex_mcp_tool_approval_is_detected_with_tool_name() {
    let screen = lines(
        "• Done. Reporting back.\n\
             \n\
             Allow the ccpanes MCP server to run tool \"update_task_binding\"?\n\
             \n\
             › 1. Yes, provide the requested info\n\
               2. No, but continue without it\n\
             \n\
             Press enter to confirm or esc to cancel",
    );
    assert_eq!(
        detect_pending_approval(&screen).as_deref(),
        Some("Allow the ccpanes MCP server to run tool \"update_task_binding\"?")
    );
}

#[test]
fn codex_command_approval_inside_frame_is_detected() {
    let screen = lines(
        "│ Would you like to run the following command? │\n\
             │ $ rm -rf build                               │\n\
             │ › 1. Yes, proceed (y)                         │",
    );
    assert_eq!(
        detect_pending_approval(&screen).as_deref(),
        Some("Would you like to run the following command?")
    );
}

#[test]
fn model_question_without_dialog_options_is_not_an_approval() {
    let screen = lines("I refactored the parser.\nDo you want to proceed?\n\n› ");
    assert_eq!(detect_pending_approval(&screen), None);
}

#[test]
fn stale_dialog_scrolled_above_scan_window_is_ignored() {
    let mut screen = lines("Would you like to run the following command?\n› 1. Yes, proceed (y)");
    screen.extend((0..APPROVAL_SCAN_LINES).map(|i| format!("output {i}")));
    assert_eq!(detect_pending_approval(&screen), None);
}

#[test]
fn options_above_the_question_do_not_count() {
    let screen = lines("1. Yes, earlier menu\nWould you like to run the following command?");
    assert_eq!(detect_pending_approval(&screen), None);
}

#[test]
fn only_live_statuses_are_probed() {
    assert!(status_may_hide_approval(SessionStatus::Active));
    assert!(status_may_hide_approval(SessionStatus::Idle));
    assert!(status_may_hide_approval(SessionStatus::ToolRunning));
    assert!(!status_may_hide_approval(SessionStatus::WaitingInput));
    assert!(!status_may_hide_approval(SessionStatus::Exited));
    assert!(!status_may_hide_approval(SessionStatus::Error));
}

const CODEX_UPDATE_MENU: &str = "\n  Update available · 0.177.4 → 0.178.0\n  Release notes: https://example.com\n\n› 1. Update now\n  2. Skip\n  3. Skip until next version\n\n  enter continue · esc skip";

#[test]
fn update_menu_is_described_but_is_not_an_approval() {
    let screen = lines(CODEX_UPDATE_MENU);
    assert_eq!(
        describe_waiting_prompt(&screen).as_deref(),
        Some("Update available · 0.177.4 → 0.178.0")
    );
    assert_eq!(detect_pending_approval(&screen), None);
}

#[test]
fn update_footer_without_the_menu_is_not_a_waiting_prompt() {
    let screen = lines("Update available! Run: brew upgrade\n\n› \n  esc to cancel");
    assert_eq!(describe_waiting_prompt(&screen), None);
}

#[test]
fn approval_question_wins_the_description() {
    let screen = lines("Would you like to run the following command?\n› 1. Yes, proceed (y)");
    assert_eq!(
        describe_waiting_prompt(&screen).as_deref(),
        Some("Would you like to run the following command?")
    );
}

struct Session {
    status: Option<SessionStatus>,
    source: Option<StatusSource>,
    screen: &'static str,
    pasted: std::sync::Mutex<Vec<String>>,
}

impl TerminalBackend for Session {
    fn create_session(&self, _: crate::models::CreateSessionRequest) -> AppResult<String> {
        Err(AppError::from("unused"))
    }
    fn write(&self, _: &str, _: &str) -> AppResult<()> {
        panic!("must use paste_text")
    }
    fn paste_text(&self, _: &str, text: &str) -> AppResult<()> {
        self.pasted.lock().unwrap().push(text.to_string());
        Ok(())
    }
    fn submit_text_to_session(&self, _: &str, _: &str) -> AppResult<()> {
        panic!("must not press Enter")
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
                "statusSource": self.source,
                "lastOutputAt": 0,
                "updatedAt": 0,
            }))
            .expect("status")
        }))
    }
    fn get_session_output(
        &self,
        session_id: &str,
        _: usize,
    ) -> AppResult<crate::services::terminal_service::SessionOutput> {
        Ok(crate::services::terminal_service::SessionOutput {
            exited: None,
            retained: None,
            session_id: session_id.to_string(),
            lines: lines(self.screen),
        })
    }
    fn get_session_replay_snapshot(
        &self,
        _: &str,
    ) -> AppResult<Option<crate::models::TerminalReplaySnapshot>> {
        Ok(None)
    }
}

/// 返回错误码（成功为 `None`）和实际写进去的内容。
fn paste(
    status: Option<SessionStatus>,
    source: Option<StatusSource>,
    screen: &'static str,
) -> (Option<String>, Vec<String>) {
    let session = Session {
        status,
        source,
        screen,
        pasted: Default::default(),
    };
    let code = paste_into_session(&session, "s1", "[ref] ")
        .err()
        .map(|error| error.code().expect("coded").to_string());
    (code, session.pasted.into_inner().unwrap())
}

#[test]
fn paste_is_refused_while_the_session_waits_for_an_answer() {
    let refused = (Some("TERMINAL_AWAITING_ANSWER".to_string()), vec![]);
    let dialog = "Would you like to run the following command?\n› 1. Yes, proceed (y)";
    assert_eq!(paste(Some(SessionStatus::WaitingInput), None, ""), refused);
    assert_eq!(
        paste(Some(SessionStatus::ToolRunning), None, dialog),
        refused
    );
    assert_eq!(
        paste(
            Some(SessionStatus::WaitingInput),
            Some(StatusSource::PtyWeak),
            dialog
        ),
        refused
    );
    assert_eq!(
        paste(None, None, ""),
        (Some("TERMINAL_NOT_FOUND".to_string()), vec![])
    );
}

#[test]
fn paste_reaches_a_session_that_only_looks_like_it_waits() {
    let sent = (None, vec!["[ref] ".to_string()]);
    assert_eq!(paste(Some(SessionStatus::Idle), None, "› "), sent);
    // 空闲 TUI 底栏的 `>` 也会被弱判据当成等输入
    assert_eq!(
        paste(
            Some(SessionStatus::WaitingInput),
            Some(StatusSource::PtyWeak),
            "> "
        ),
        sent
    );
}
