use super::*;

/// Owns just the newly created child until all essential I/O/wait threads exist.
/// A failed OS thread allocation must roll back that launch, not crash other panes.
pub(super) struct LaunchThreadGuard<'a> {
    service: &'a TerminalService,
    session_id: String,
    process: Arc<dyn PtyProcess>,
    armed: bool,
}

impl<'a> LaunchThreadGuard<'a> {
    pub(super) fn new(
        service: &'a TerminalService,
        session_id: &str,
        process: Arc<dyn PtyProcess>,
    ) -> Self {
        Self {
            service,
            session_id: session_id.to_owned(),
            process,
            armed: true,
        }
    }
    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for LaunchThreadGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Some(session) = self
            .service
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.session_id)
        {
            session.cancelled.store(true, Ordering::Release);
            session.output_flow.release();
            if let Some(cleanup) = session.managed_pi_state_cleanup {
                cleanup.cleanup();
            }
            if let Some(cleanup) = session.managed_wsl_pi_state_cleanup {
                cleanup.cleanup();
            }
        }
        self.service
            .input_mutexes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.session_id);
        if let Err(error) = self.process.kill() {
            error!(%error, session_id = %self.session_id, "failed-launch child kill failed");
        }
        self.process.close_output();
        if let Err(error) = self.process.wait() {
            error!(%error, session_id = %self.session_id, "failed-launch child reap failed");
        }
        wsl_codex::cleanup_session_mcp_configs(self.service.app_paths.data_dir(), &self.session_id);
    }
}

pub(super) fn spawn_error(stage: &str, error: std::io::Error) -> anyhow::Error {
    anyhow::Error::new(AppError::coded("TERMINAL_THREAD_START_FAILED", format!("Cannot start terminal {stage} thread: {error}. The new launch was stopped; existing sessions remain running.")))
}

#[cfg(test)]
#[path = "launch_threads_tests.rs"]
mod tests;
