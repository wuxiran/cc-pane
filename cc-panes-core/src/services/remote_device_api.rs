//! Paired clients talk to cc-panes-web. Its process owns and renews the
//! underlying daemon lease. Never fall back to the private /claim protocol.

use super::{parse_json_response, session_path, AppResult, TerminalDaemonClient};

impl TerminalDaemonClient {
    pub(in crate::services) fn adopt_web_session(&self, session_id: &str) -> AppResult<bool> {
        let response = self.request(
            "POST",
            &session_path(session_id, "/adopt"),
            true,
            Some("{}"),
        )?;
        parse_json_response(&response)
    }
}
