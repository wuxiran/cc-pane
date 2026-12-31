//! Query-time detection of CLI approval dialogs (issue #64-#4).
//!
//! Codex has no hook for its approval overlays ("Allow the ccpanes MCP server to
//! run tool ...?", "Would you like to run the following command?"), and PTY chunk
//! inference only sees partial redraws, so a worker blocked on such a dialog used
//! to report `active` / `idle` for as long as nobody pressed a key. The plain
//! output buffer is a rendered screen (cursor moves overwrite cells), so reading
//! its bottom rows tells whether the dialog is *currently* displayed.
//!
//! Both a question line and an option/footer line must be visible: a model
//! merely writing "Do you want to proceed?" in its answer is not an approval
//! dialog, and misreporting `idle` as `waitingInput` would stall leaders.

use super::terminal_service::{SessionStatus, SessionStatusInfo, StatusSource};
use super::TerminalBackend;
use crate::utils::{AppError, AppResult};

/// Rendered rows inspected from the bottom of the screen.
pub const APPROVAL_SCAN_LINES: usize = 40;
const MAX_PROMPT_CHARS: usize = 200;

const QUESTION_MARKERS: &[&str] = &[
    // Codex approval overlays.
    "mcp server to run tool",
    "would you like to run the following command",
    "would you like to make the following edits",
    "do you want to approve network access",
    // Claude Code permission dialogs (normally reported by the Notification hook;
    // kept as a fallback when hooks are missing).
    "do you want to proceed?",
    "do you want to make this edit",
    "do you want to create ",
    "do you want to allow",
];

const CHOICE_MARKERS: &[&str] = &["1. yes", "press enter to confirm", "esc to cancel", "(y/n)"];

/// Codex's startup update menu. Its own choice line is required: other CLIs print
/// "Update available" in a footer without blocking on it.
const UPDATE_MARKER: &str = "update available";
const UPDATE_CHOICE_MARKER: &str = "skip until next version";

fn strip_frame(line: &str) -> &str {
    line.trim_matches(|c: char| {
        c.is_whitespace() || matches!(c, '│' | '┃' | '║' | '|' | '╭' | '╰' | '╮' | '╯' | '─')
    })
}

/// Returns the visible approval question, if the bottom of the rendered screen
/// currently shows an approval dialog.
pub fn detect_pending_approval(lines: &[String]) -> Option<String> {
    let start = lines.len().saturating_sub(APPROVAL_SCAN_LINES);
    let window = &lines[start..];
    let lowered: Vec<String> = window.iter().map(|line| line.to_lowercase()).collect();
    let question = lowered
        .iter()
        .rposition(|line| QUESTION_MARKERS.iter().any(|marker| line.contains(marker)))?;
    // Options are rendered below the question; anything above it is stale text.
    let has_choice = lowered[question..]
        .iter()
        .any(|line| CHOICE_MARKERS.iter().any(|marker| line.contains(marker)));
    if !has_choice {
        return None;
    }
    let prompt: String = strip_frame(&window[question])
        .chars()
        .take(MAX_PROMPT_CHARS)
        .collect();
    Some(prompt)
}

/// The text of whatever the CLI is blocked on right now: an approval question or
/// the startup update menu. `None` when the screen shows neither.
pub fn describe_waiting_prompt(lines: &[String]) -> Option<String> {
    detect_pending_approval(lines).or_else(|| detect_update_menu(lines))
}

fn detect_update_menu(lines: &[String]) -> Option<String> {
    let start = lines.len().saturating_sub(APPROVAL_SCAN_LINES);
    let window = &lines[start..];
    let heading = window
        .iter()
        .rposition(|line| line.to_lowercase().contains(UPDATE_MARKER))?;
    window[heading..]
        .iter()
        .any(|line| line.to_lowercase().contains(UPDATE_CHOICE_MARKER))
        .then(|| {
            strip_frame(&window[heading])
                .chars()
                .take(MAX_PROMPT_CHARS)
                .collect()
        })
}

/// Only live, non-blocked states can be hiding a dialog. `waitingInput` is already
/// correct; `exited` / `error` must never be upgraded.
pub fn status_may_hide_approval(status: SessionStatus) -> bool {
    !matches!(
        status,
        SessionStatus::WaitingInput | SessionStatus::Exited | SessionStatus::Error
    )
}

/// 状态本身是否说明会话真的停下来等人。画面弱判据（TUI 底栏的 `>`、问号结尾的回复）不算。
fn status_blocks_input(info: &SessionStatusInfo) -> bool {
    info.status == SessionStatus::WaitingInput && info.status_source != Some(StatusSource::PtyWeak)
}

/// 会话此刻是否停在审批框 / 选择菜单上：先看状态，再看画面（有的 CLI 没有对应 hook）。
/// 会话不存在返回 `None`。只用状态和画面两个老接口，对旧 daemon 同样有效。
pub fn session_awaits_answer(
    backend: &dyn TerminalBackend,
    session_id: &str,
) -> AppResult<Option<bool>> {
    let Some(info) = backend.get_session_status(session_id)? else {
        return Ok(None);
    };
    if status_blocks_input(&info) {
        return Ok(Some(true));
    }
    // 弱判据的「等输入」也要看画面；已退出 / 出错的不会有对话框。
    if matches!(info.status, SessionStatus::Exited | SessionStatus::Error) {
        return Ok(Some(false));
    }
    let output = backend.get_session_output(session_id, APPROVAL_SCAN_LINES)?;
    Ok(Some(describe_waiting_prompt(&output.lines).is_some()))
}

/// 把一段文字放进会话的输入框，不回车。停在审批框 / 菜单上时拒绝：那里每个字符都会被当成
/// 按键，可能替用户批准或拒绝。
pub fn paste_into_session(
    backend: &dyn TerminalBackend,
    session_id: &str,
    text: &str,
) -> AppResult<()> {
    match session_awaits_answer(backend, session_id)? {
        None => Err(AppError::coded(
            "TERMINAL_NOT_FOUND",
            "Terminal session not found",
        )),
        Some(true) => Err(AppError::coded(
            "TERMINAL_AWAITING_ANSWER",
            "The session is waiting for an answer; nothing was inserted",
        )),
        Some(false) => backend.paste_text(session_id, text),
    }
}

#[cfg(test)]
#[path = "pending_approval_tests.rs"]
mod tests;
