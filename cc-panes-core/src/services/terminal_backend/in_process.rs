//! 进程内后端：共享一个 `TerminalService`。

use super::*;

#[derive(Clone)]
pub struct InProcessTerminalBackend {
    service: Arc<TerminalService>,
}

impl InProcessTerminalBackend {
    pub fn new(service: Arc<TerminalService>) -> Self {
        Self { service }
    }
}

impl TerminalBackend for InProcessTerminalBackend {
    fn create_session(&self, request: CreateSessionRequest) -> AppResult<String> {
        <TerminalService as TerminalBackend>::create_session(self.service.as_ref(), request)
    }

    fn create_session_with_outcome(
        &self,
        request: CreateSessionRequest,
    ) -> AppResult<CreateSessionOutcome> {
        <TerminalService as TerminalBackend>::create_session_with_outcome(
            self.service.as_ref(),
            request,
        )
    }

    fn create_session_published(
        &self,
        request: CreateSessionRequest,
        publisher: &SessionPublisher,
    ) -> AppResult<CreateSessionOutcome> {
        <TerminalService as TerminalBackend>::create_session_published(
            self.service.as_ref(),
            request,
            publisher,
        )
    }

    fn write(&self, session_id: &str, data: &str) -> AppResult<()> {
        <TerminalService as TerminalBackend>::write(self.service.as_ref(), session_id, data)
    }

    fn set_shared_mcp_url_override(&self, urls: Option<HashMap<String, String>>) {
        self.service.set_shared_mcp_url_override(urls);
    }

    fn write_reply(&self, session_id: &str, data: &str) -> AppResult<()> {
        <TerminalService as TerminalBackend>::write_reply(self.service.as_ref(), session_id, data)
    }

    fn paste_text(&self, session_id: &str, text: &str) -> AppResult<()> {
        <TerminalService as TerminalBackend>::paste_text(self.service.as_ref(), session_id, text)
    }

    fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
        <TerminalService as TerminalBackend>::submit_text_to_session(
            self.service.as_ref(),
            session_id,
            text,
        )
    }

    fn is_paste_ready(&self, session_id: &str) -> AppResult<bool> {
        <TerminalService as TerminalBackend>::is_paste_ready(self.service.as_ref(), session_id)
    }

    fn resize(&self, session_id: &str, cols: u16, rows: u16) -> AppResult<()> {
        <TerminalService as TerminalBackend>::resize(self.service.as_ref(), session_id, cols, rows)
    }

    fn kill(&self, session_id: &str) -> AppResult<()> {
        <TerminalService as TerminalBackend>::kill(self.service.as_ref(), session_id)
    }

    fn kill_with_reason(&self, session_id: &str, reason: KillReason) -> AppResult<()> {
        <TerminalService as TerminalBackend>::kill_with_reason(
            self.service.as_ref(),
            session_id,
            reason,
        )
    }

    fn kill_and_confirm(
        &self,
        session_id: &str,
        reason: KillReason,
        within: std::time::Duration,
    ) -> AppResult<KillConfirmation> {
        TerminalService::kill_and_confirm(self.service.as_ref(), session_id, reason, within)
    }

    fn cancel_launch(&self, launch_id: &str) -> AppResult<()> {
        <TerminalService as TerminalBackend>::cancel_launch(self.service.as_ref(), launch_id)
    }

    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
        <TerminalService as TerminalBackend>::get_all_status(self.service.as_ref())
    }

    fn get_session_status(&self, session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
        <TerminalService as TerminalBackend>::get_session_status(self.service.as_ref(), session_id)
    }

    fn get_session_output(&self, session_id: &str, lines: usize) -> AppResult<SessionOutput> {
        <TerminalService as TerminalBackend>::get_session_output(
            self.service.as_ref(),
            session_id,
            lines,
        )
    }

    fn get_session_replay_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalReplaySnapshot>> {
        <TerminalService as TerminalBackend>::get_session_replay_snapshot(
            self.service.as_ref(),
            session_id,
        )
    }

    fn store_session_checkpoint(
        &self,
        session_id: &str,
        checkpoint: TerminalCheckpoint,
    ) -> AppResult<StoreCheckpointOutcome> {
        <TerminalService as TerminalBackend>::store_session_checkpoint(
            self.service.as_ref(),
            session_id,
            checkpoint,
        )
    }

    fn get_session_recovery_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalRecoverySnapshot>> {
        <TerminalService as TerminalBackend>::get_session_recovery_snapshot(
            self.service.as_ref(),
            session_id,
        )
    }

    fn find_session_id_by_launch_id(&self, launch_id: &str) -> AppResult<Option<String>> {
        <TerminalService as TerminalBackend>::find_session_id_by_launch_id(
            self.service.as_ref(),
            launch_id,
        )
    }

    fn apply_hook_status(&self, session_id: &str, status: SessionStatus) -> AppResult<()> {
        <TerminalService as TerminalBackend>::apply_hook_status(
            self.service.as_ref(),
            session_id,
            status,
        )
    }

    fn set_resource_policy(
        &self,
        session_id: &str,
        policy: SessionResourcePolicy,
    ) -> AppResult<ResourcePolicyStatus> {
        <TerminalService as TerminalBackend>::set_resource_policy(
            self.service.as_ref(),
            session_id,
            policy,
        )
    }

    fn clear_job_memory_warning(&self, session_id: &str) -> AppResult<bool> {
        <TerminalService as TerminalBackend>::clear_job_memory_warning(
            self.service.as_ref(),
            session_id,
        )
    }

    fn terminal_link_context(&self, session_id: &str) -> AppResult<Option<TerminalLinkContext>> {
        self.service.terminal_link_context(session_id)
    }

    fn automatic_write_authority(&self, _session_id: &str) -> AppResult<AutomaticWriteAuthority> {
        Ok(AutomaticWriteAuthority::ExclusiveInProcess)
    }

    fn ack_terminal_output(&self, session_id: &str, processed_end_seq: u64) {
        <TerminalService as TerminalBackend>::ack_terminal_output(
            self.service.as_ref(),
            session_id,
            processed_end_seq,
        )
    }

    fn get_terminal_flow_diagnostics(&self, session_id: &str) -> Option<OutputFlowDiagnostics> {
        <TerminalService as TerminalBackend>::get_terminal_flow_diagnostics(
            self.service.as_ref(),
            session_id,
        )
    }

    fn get_session_launch_env(
        &self,
        session_id: &str,
    ) -> Option<crate::services::terminal_service::SessionLaunchEnv> {
        self.service.get_session_launch_env(session_id)
    }

    fn get_redaction_stats(
        &self,
        session_id: &str,
    ) -> Option<crate::services::redact_gateway::RedactionStats> {
        <TerminalService as TerminalBackend>::get_redaction_stats(self.service.as_ref(), session_id)
    }

    fn get_redaction_status(
        &self,
        session_id: &str,
    ) -> crate::services::redact_gateway::RedactionRouteStatus {
        <TerminalService as TerminalBackend>::get_redaction_status(
            self.service.as_ref(),
            session_id,
        )
    }
}
