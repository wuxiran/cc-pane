//! 一次启动的过程管理：取消、占位、失败清理与阶段日志。

use super::*;

pub(super) fn launch_cancelled_error(launch_id: Option<&str>, stage: &str) -> AppError {
    let mut params = HashMap::from([("stage".to_string(), stage.to_string())]);
    if let Some(launch_id) = launch_id {
        params.insert("launchId".to_string(), launch_id.to_string());
    }
    AppError::coded_with_params(
        "LAUNCH_CANCELLED",
        format!("Terminal launch was cancelled during {stage}"),
        params,
    )
}

pub(super) fn log_launch_stage(
    launch_id: Option<&str>,
    session_id: Option<&str>,
    cli_tool: CliTool,
    runtime_kind: &str,
    started_at: Instant,
    stage: &str,
    outcome: &str,
) {
    info!(
        launch_id = launch_id.unwrap_or("<none>"),
        session_id = session_id.unwrap_or("<pending>"),
        cli_tool = cli_tool.as_id(),
        runtime_kind,
        stage,
        elapsed_ms = started_at.elapsed().as_millis() as u64,
        outcome,
        "terminal launch stage"
    );
}

/// Keeps adapter-created managed Pi state owned by the launch until the PTY
/// session has been registered. Every early return after Pi builds its command
/// then tears down the isolated directory automatically.
pub(super) struct PendingPiManagedStateCleanup {
    pub(super) cleanup: Option<PiManagedStateCleanup>,
}

impl PendingPiManagedStateCleanup {
    pub(super) fn new(cleanup: Option<PiManagedStateCleanup>) -> Self {
        Self { cleanup }
    }

    pub(super) fn disarm(&mut self) {
        self.cleanup = None;
    }
}

impl Drop for PendingPiManagedStateCleanup {
    fn drop(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            cleanup.cleanup();
        }
    }
}

/// The WSL Pi directory only exists after the PTY begins its WSL launch. Keep
/// its cleanup descriptor armed until the terminal session owns it, including
/// the narrow cancellation window after a PTY has been spawned.
pub(super) struct PendingWslManagedPiStateCleanup {
    pub(super) cleanup: Option<WslManagedPiStateCleanup>,
}

impl PendingWslManagedPiStateCleanup {
    pub(super) fn new(cleanup: Option<WslManagedPiStateCleanup>) -> Self {
        Self { cleanup }
    }

    pub(super) fn disarm(&mut self) {
        self.cleanup = None;
    }
}

impl Drop for PendingWslManagedPiStateCleanup {
    fn drop(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            cleanup.cleanup();
        }
    }
}

pub(super) struct LaunchReservation<'a> {
    pub(super) active_launches: &'a Mutex<HashSet<String>>,
    pub(super) launch_id: String,
}

impl Drop for LaunchReservation<'_> {
    fn drop(&mut self) {
        if let Ok(mut active_launches) = self.active_launches.lock() {
            active_launches.remove(&self.launch_id);
        }
    }
}

impl TerminalService {
    pub(super) fn ensure_launch_active(&self, launch_id: Option<&str>, stage: &str) -> Result<()> {
        let Some(launch_id) = launch_id.filter(|value| !value.trim().is_empty()) else {
            return Ok(());
        };
        let cancelled = self
            .cancelled_launches
            .lock()
            .map_err(|_| anyhow!("cancelled launches lock poisoned"))?
            .remove(launch_id)
            .is_some();
        if !cancelled {
            return Ok(());
        }
        warn!(
            launch_id,
            stage, "terminal launch cancelled before session became ready"
        );
        Err(anyhow::Error::new(launch_cancelled_error(
            Some(launch_id),
            stage,
        )))
    }

    pub(super) fn reserve_launch(
        &self,
        launch_id: Option<&str>,
    ) -> Result<Option<LaunchReservation<'_>>> {
        let Some(launch_id) = launch_id.filter(|value| !value.trim().is_empty()) else {
            return Ok(None);
        };
        let launch_id = launch_id.trim();
        let mut active_launches = self
            .active_launches
            .lock()
            .map_err(|_| anyhow!("active launches lock poisoned"))?;
        if active_launches.contains(launch_id) {
            return Err(anyhow::Error::new(AppError::coded_with_params(
                "LAUNCH_DUPLICATE",
                format!("A terminal launch with id '{launch_id}' is already active"),
                HashMap::from([(String::from("launchId"), launch_id.to_string())]),
            )));
        }
        // launch_id 是业务字段：active_launches → session_meta（不需要 host 表）。
        let session_meta = self
            .session_meta
            .lock()
            .map_err(|_| anyhow!("sessions lock poisoned"))?;
        if session_meta
            .values()
            .any(|session| session.launch_id.as_deref() == Some(launch_id))
        {
            return Err(anyhow::Error::new(AppError::coded_with_params(
                "LAUNCH_DUPLICATE",
                format!("A terminal session for launch id '{launch_id}' already exists"),
                HashMap::from([(String::from("launchId"), launch_id.to_string())]),
            )));
        }
        active_launches.insert(launch_id.to_string());
        Ok(Some(LaunchReservation {
            active_launches: &self.active_launches,
            launch_id: launch_id.to_string(),
        }))
    }

    /// Cancel a launch before or after it has registered its session. The cancellation marker and
    /// session lookup use the same lock order as registration, closing the late-response race.
    pub fn cancel_launch(&self, launch_id: &str) -> AppResult<()> {
        let launch_id = launch_id.trim();
        if launch_id.is_empty() {
            return Ok(());
        }

        let session_ids = {
            let mut cancelled_launches = self
                .cancelled_launches
                .lock()
                .map_err(|_| AppError::from("cancelled launches lock poisoned"))?;
            let cutoff = Instant::now() - Duration::from_secs(300);
            cancelled_launches.retain(|_, created_at| *created_at >= cutoff);
            cancelled_launches.insert(launch_id.to_string(), Instant::now());

            // cancelled_launches → session_meta：登记方在持有 cancelled_launches 时成对写入
            // 两张表，所以只查 meta 与拆分前查整张会话表看到的是同一集合。
            let session_meta = self
                .session_meta
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            let session_ids = session_meta
                .iter()
                .filter(|(_, session)| session.launch_id.as_deref() == Some(launch_id))
                .map(|(session_id, _)| session_id.clone())
                .collect::<Vec<_>>();
            if !session_ids.is_empty() {
                cancelled_launches.remove(launch_id);
            }
            session_ids
        };

        for session_id in session_ids {
            match self.kill_with_reason(&session_id, KillReason::LaunchTimeout) {
                Ok(()) | Err(AppError::NotFound(_)) => Ok(()),
                Err(error) => Err(error),
            }?;
        }
        Ok(())
    }

    pub fn find_session_id_by_launch_id(&self, launch_id: &str) -> Option<String> {
        if launch_id.trim().is_empty() {
            return None;
        }
        let session_meta = self.session_meta.lock().ok()?;
        session_meta.iter().find_map(|(session_id, session)| {
            (session.launch_id.as_deref() == Some(launch_id)).then(|| session_id.clone())
        })
    }
}
