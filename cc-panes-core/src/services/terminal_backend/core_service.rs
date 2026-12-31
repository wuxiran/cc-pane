//! `TerminalService` 直接作为后端：逐项转发到进程内实现。

use super::*;

fn create_core_session(
    service: &TerminalService,
    request: CreateSessionRequest,
    publisher: Option<&SessionPublisher>,
) -> AppResult<CreateSessionOutcome> {
    TerminalService::create_session_with_outcome(
        service,
        request.launch_id.as_deref(),
        &request.project_path,
        request.cols,
        request.rows,
        request.workspace_name.as_deref(),
        request.provider_id.as_deref(),
        request.provider_account_id.as_deref(),
        request.model_id.as_deref(),
        request.provider_selection,
        request.launch_profile_id.as_deref(),
        request.workspace_path.as_deref(),
        request.workspace_snapshot_id.as_deref(),
        request.effective_cli_tool(),
        request.resume_id.as_deref(),
        request.skip_mcp,
        request.append_system_prompt.as_deref(),
        request.initial_prompt.as_deref(),
        request.yolo_mode,
        request.adapter_options.as_ref(),
        request.extra_env.as_ref(),
        request.ssh.as_ref(),
        request.wsl.as_ref(),
        request.launch_cwd.as_deref(),
        &request.extra_mcp_servers,
        publisher,
    )
    .map_err(|error| {
        error
            .downcast_ref::<AppError>()
            .cloned()
            .unwrap_or_else(|| AppError::from(error))
    })
}

impl TerminalBackend for TerminalService {
    fn create_session(&self, request: CreateSessionRequest) -> AppResult<String> {
        create_core_session(self, request, None).map(|outcome| outcome.session_id)
    }

    fn create_session_with_outcome(
        &self,
        request: CreateSessionRequest,
    ) -> AppResult<CreateSessionOutcome> {
        create_core_session(self, request, None)
    }

    fn create_session_published(
        &self,
        request: CreateSessionRequest,
        publisher: &SessionPublisher,
    ) -> AppResult<CreateSessionOutcome> {
        create_core_session(self, request, Some(publisher))
    }

    fn write(&self, session_id: &str, data: &str) -> AppResult<()> {
        TerminalService::write(self, session_id, data).map_err(AppError::from)
    }

    fn write_reply(&self, session_id: &str, data: &str) -> AppResult<()> {
        TerminalService::write_reply(self, session_id, data).map_err(AppError::from)
    }

    fn paste_text(&self, session_id: &str, text: &str) -> AppResult<()> {
        TerminalService::paste_text(self, session_id, text)
    }

    fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
        TerminalService::submit_text_to_session(self, session_id, text)
    }

    fn is_paste_ready(&self, session_id: &str) -> AppResult<bool> {
        TerminalService::is_paste_ready(self, session_id)
    }

    fn resize(&self, session_id: &str, cols: u16, rows: u16) -> AppResult<()> {
        TerminalService::resize(self, session_id, cols, rows).map_err(AppError::from)
    }

    fn kill(&self, session_id: &str) -> AppResult<()> {
        TerminalService::kill(self, session_id)
    }

    fn kill_with_reason(&self, session_id: &str, reason: KillReason) -> AppResult<()> {
        TerminalService::kill_with_reason(self, session_id, reason)
    }

    fn kill_and_confirm(
        &self,
        session_id: &str,
        reason: KillReason,
        within: std::time::Duration,
    ) -> AppResult<KillConfirmation> {
        TerminalService::kill_and_confirm(self, session_id, reason, within)
    }

    fn cancel_launch(&self, launch_id: &str) -> AppResult<()> {
        TerminalService::cancel_launch(self, launch_id)
    }

    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
        TerminalService::get_all_status(self).map_err(AppError::from)
    }

    fn get_session_status(&self, session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
        TerminalService::get_session_status(self, session_id).map_err(AppError::from)
    }

    fn get_session_output(&self, session_id: &str, lines: usize) -> AppResult<SessionOutput> {
        TerminalService::get_session_output(self, session_id, lines).map_err(AppError::from)
    }

    fn get_session_replay_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalReplaySnapshot>> {
        TerminalService::get_session_replay_snapshot(self, session_id).map_err(AppError::from)
    }

    fn store_session_checkpoint(
        &self,
        session_id: &str,
        checkpoint: TerminalCheckpoint,
    ) -> AppResult<StoreCheckpointOutcome> {
        TerminalService::store_session_checkpoint(self, session_id, checkpoint)
    }

    fn get_session_recovery_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalRecoverySnapshot>> {
        TerminalService::get_session_recovery_snapshot(self, session_id)
    }

    fn ack_terminal_output(&self, session_id: &str, processed_end_seq: u64) {
        let _ = TerminalService::ack_terminal_output(self, session_id, processed_end_seq);
    }

    fn get_terminal_flow_diagnostics(&self, session_id: &str) -> Option<OutputFlowDiagnostics> {
        TerminalService::get_terminal_flow_diagnostics(self, session_id)
            .ok()
            .flatten()
    }

    fn get_session_launch_env(
        &self,
        session_id: &str,
    ) -> Option<crate::services::terminal_service::SessionLaunchEnv> {
        TerminalService::get_session_launch_env(self, session_id)
    }

    fn get_redaction_stats(
        &self,
        session_id: &str,
    ) -> Option<crate::services::redact_gateway::RedactionStats> {
        crate::services::redact_gateway::RedactGateway::global().session_stats(session_id)
    }

    /// 网关与会话同进程：登记表就是权威答案，没登记即确定未路由。
    fn get_redaction_status(
        &self,
        session_id: &str,
    ) -> crate::services::redact_gateway::RedactionRouteStatus {
        use crate::services::redact_gateway::RedactionRouteStatus;
        match <Self as TerminalBackend>::get_redaction_stats(self, session_id) {
            Some(stats) => RedactionRouteStatus::Routed { stats },
            None => RedactionRouteStatus::NotRouted,
        }
    }

    fn apply_scrollback_setting(&self, scrollback_rows: u32) {
        let _ = TerminalService::apply_scrollback_setting(self, scrollback_rows);
    }

    fn find_session_id_by_launch_id(&self, launch_id: &str) -> AppResult<Option<String>> {
        Ok(TerminalService::find_session_id_by_launch_id(
            self, launch_id,
        ))
    }

    fn apply_hook_status(&self, session_id: &str, status: SessionStatus) -> AppResult<()> {
        TerminalService::apply_hook_status(self, session_id, status);
        Ok(())
    }

    fn set_resource_policy(
        &self,
        session_id: &str,
        policy: SessionResourcePolicy,
    ) -> AppResult<ResourcePolicyStatus> {
        TerminalService::set_resource_policy(self, session_id, policy)
    }

    fn clear_job_memory_warning(&self, session_id: &str) -> AppResult<bool> {
        TerminalService::clear_job_memory_warning(self, session_id)
    }

    fn terminal_link_context(&self, session_id: &str) -> AppResult<Option<TerminalLinkContext>> {
        TerminalService::terminal_link_context(self, session_id)
    }

    fn automatic_write_authority(&self, _session_id: &str) -> AppResult<AutomaticWriteAuthority> {
        Ok(AutomaticWriteAuthority::ExclusiveInProcess)
    }
}
