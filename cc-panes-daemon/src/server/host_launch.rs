//! Host-created PTYs use the same registry and generation as the private daemon API.
//! They are initially unclaimed. The primary desktop claims after accepting the outbox entry.
use super::*;
use cc_panes_core::services::{CreateSessionOutcome, SessionRestoreService};
use cc_panes_core::utils::AppResult;

impl DaemonConfig {
    pub(crate) fn create_host_session(
        &self,
        mut request: CoreCreateSessionRequest,
        restore: &SessionRestoreService,
        check: impl Fn() -> AppResult<()> + Send + Sync + 'static,
    ) -> AppResult<CreateSessionOutcome> {
        let _creation = self.begin_create()?;
        let anchors = mint_birth_anchors();
        request.origin_tab_id.get_or_insert(anchors.tab_id);
        request
            .origin_terminal_pane_id
            .get_or_insert(anchors.terminal_pane_id);
        let request = normalize_session_request_for_current_host(request);
        let mut evidence = TerminalSessionProvenance {
            session_id: String::new(),
            daemon_generation: self.inner.started_at,
            birth_nonce: generate_token(),
            origin_instance_id: None,
            origin_layout_id: request.origin_layout_id.clone(),
            origin_tab_id: request.origin_tab_id.clone(),
            origin_terminal_pane_id: request.origin_terminal_pane_id.clone(),
            project_path: request.project_path.clone(),
            runtime_kind: request_runtime_kind(&request).to_string(),
            cli_tool: request.effective_cli_tool().as_id().to_string(),
            resume_id: request.resume_id.clone(),
            created_at_ms: current_epoch_millis(),
        };
        let config = self.clone();
        let birth = evidence.clone();
        let check = Arc::new(check);
        let before_publish = check.clone();
        let publisher = move |id: &str, register: &mut dyn FnMut() -> anyhow::Result<()>| {
            before_publish()?;
            let _visibility = config.inner.session_visibility.blocking_write();
            register()?;
            let mut row = birth.clone();
            row.session_id = id.into();
            config
                .inner
                .session_provenance
                .write()
                .insert(id.into(), row);
            config.touch_session(id);
            Ok(())
        };
        check()?;
        let backend = self.terminal_backend();
        let outcome = backend.create_session_published(request.clone(), &publisher)?;
        let id = &outcome.session_id;
        evidence.session_id.clone_from(id);
        let persist = || -> AppResult<()> {
            check()?;
            restore.save_provenance(&evidence).map_err(AppError::from)?;
            if let Some(row) =
                cc_panes_core::models::SavedSession::from_creation(&request, &evidence)
            {
                restore
                    .save_initial_observation(&row)
                    .map_err(AppError::from)?;
            }
            check()
        };
        if let Err(error) = persist() {
            if let Err(kill) = backend.kill_with_reason(id, KillReason::Unknown) {
                tracing::warn!(%id, %kill, "failed to reap unpublished host session");
            } else {
                self.remove_session_activity(id);
            }
            return Err(error);
        }
        Ok(outcome)
    }
}
