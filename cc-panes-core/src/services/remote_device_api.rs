//! Paired clients talk to cc-panes-web. Its process owns and renews the
//! underlying daemon lease. Never fall back to the private /claim protocol.

use super::{parse_json_response, session_path, AppResult, TerminalDaemonClient};

use crate::models::{RecoverySnapshotDto, TerminalRecoverySnapshot};

impl TerminalDaemonClient {
    pub(in crate::services) fn web_recovery_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalRecoverySnapshot>> {
        let Some(wire) = self.read_recovery_snapshot::<RecoverySnapshotDto>(session_id)? else {
            return Ok(None);
        };
        // This client never requests a cursor. Applying a partial delta to
        // a fresh terminal would silently drop the start of the transcript.
        if wire.since_seq.is_some() {
            return Err(crate::utils::AppError::from(
                "Expected a full Web recovery snapshot",
            ));
        }
        Ok(Some(TerminalRecoverySnapshot {
            checkpoint: wire.checkpoint.map(Into::into),
            delta: wire.delta,
            buffer_mode: wire.buffer_mode,
            end_seq: wire.end_seq,
            checkpoint_epoch: wire.checkpoint_epoch,
            delta_geometry: wire.delta_geometry,
            delta_resizes: wire.delta_resizes,
        }))
    }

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
