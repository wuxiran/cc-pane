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
