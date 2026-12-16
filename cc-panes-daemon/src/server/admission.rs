//! 准入与停机：在建会话、桌面连接、托管工作的计数，以及空闲停机判定。

use super::*;

impl DaemonConfig {
    /// 当前保持控制 WS 连接的桌面客户端数。前端孤儿对账据此 fail-closed：
    /// >1 说明多个桌面实例共享本 daemon，任何单实例的"引用全集"都是残缺视图。
    pub(crate) fn desktop_client_count(&self) -> usize {
        self.inner.admission.lock().desktops.len()
    }

    pub(super) fn register_desktop_client(
        &self,
        instance: Option<String>,
    ) -> Option<DesktopClientGuard> {
        let mut admission = self.inner.admission.lock();
        if admission.stopping {
            return None;
        }
        admission.desktops.push(instance.clone());
        Some(DesktopClientGuard {
            config: self.clone(),
            instance,
        })
    }

    /// Register daemon-hosted work that an idle shutdown must not interrupt.
    /// Probes must be non-blocking and should report busy when unsure.
    pub(crate) fn add_busy_probe(&self, probe: BusyProbe) {
        self.inner.busy_probes.lock().push(probe);
    }

    /// Admission for non-PTY work hosted by this process; shared with the ACP,
    /// bot mesh and automation services.
    pub(crate) fn hosted_work(&self) -> HostedWork {
        self.inner.hosted_work.clone()
    }

    pub(super) fn begin_create(&self) -> Result<CreateGuard, AppError> {
        let mut admission = self.inner.admission.lock();
        if admission.stopping {
            return Err(AppError::coded(
                "DAEMON_STOPPING",
                "Terminal daemon is shutting down",
            ));
        }
        admission.creating += 1;
        Ok(CreateGuard(self.clone()))
    }

    /// Keep the last registry check and the decision to stop in the same critical
    /// section as both PTY admission paths and desktop control upgrades.
    pub(crate) fn shutdown_if_idle(&self, caller: Option<&str>) -> bool {
        let mut admission = self.inner.admission.lock();
        if admission.stopping || admission.creating != 0 {
            return false;
        }
        match admission.desktops.as_slice() {
            [] => {}
            [Some(id)] if Some(id.as_str()) == caller => {}
            _ => return false,
        }
        // Unlike the informational status endpoint, a failed read is never idle.
        if !matches!(self.terminal_backend().get_all_status(), Ok(sessions) if sessions.is_empty())
        {
            return false;
        }
        // An upgrade or self-check must not stop a daemon-hosted ACP, bot or
        // automation turn (main.rs cleans those up on exit). The probes run
        // under the admission lock for that work: a new message or turn is
        // either counted here or refused as HOST_STOPPING, never lost.
        let probes = self.inner.busy_probes.lock();
        if !self
            .inner
            .hosted_work
            .stop_if_idle(|| !probes.iter().any(|probe| probe()))
        {
            return false;
        }
        drop(probes);
        admission.stopping = true;
        drop(admission);
        self.inner.shutdown_tx.send_replace(true);
        true
    }

    pub(crate) fn request_shutdown(&self) {
        self.inner.admission.lock().stopping = true;
        self.inner.shutdown_tx.send_replace(true);
    }
}

pub(crate) type BusyProbe = Arc<dyn Fn() -> bool + Send + Sync>;

#[derive(Default)]
pub(super) struct Admission {
    stopping: bool,
    pub(super) creating: usize,
    // One entry per control socket, including anonymous legacy desktops.
    desktops: Vec<Option<String>>,
}

pub(super) struct CreateGuard(DaemonConfig);

impl Drop for CreateGuard {
    fn drop(&mut self) {
        self.0.inner.admission.lock().creating -= 1;
    }
}

pub(super) struct DesktopClientGuard {
    config: DaemonConfig,
    instance: Option<String>,
}

impl Drop for DesktopClientGuard {
    fn drop(&mut self) {
        let mut admission = self.config.inner.admission.lock();
        if let Some(index) = admission
            .desktops
            .iter()
            .position(|id| id == &self.instance)
        {
            admission.desktops.swap_remove(index);
        }
    }
}
