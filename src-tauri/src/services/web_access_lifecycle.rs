//! Only a daemon advertising the companion capability may take over the Web
//! process. A lost management response is not permission to spawn a second copy.
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

pub use cc_panes_core::services::web_companion::{local_url, resolve_web_binary, WebAccessStatus};
use cc_panes_core::{
    models::settings::{AppSettings, WebAccessSettings},
    services::{
        web_companion::{Operation, Reply, WebChild, CAPABILITY},
        TerminalDaemonClient,
    },
    utils::{AppError, AppPaths, AppResult},
};

#[derive(Default)]
struct Link {
    manifest: Option<PathBuf>,
    remote: Option<String>,
    stopped: bool,
    closed: bool,
}

#[derive(Default)]
pub struct WebAccessLifecycle {
    local: WebChild,
    // Commands serialize across local stop -> handoff -> remote start. The OS
    // lock in WebChild also covers independent desktops and daemon restarts.
    link: Mutex<Link>,
}

impl Link {
    fn client(&self) -> AppResult<Option<TerminalDaemonClient>> {
        let Some(path) = self.manifest.as_ref() else {
            return Ok(None);
        };
        if !path.exists() && self.remote.is_none() {
            return Ok(None);
        }
        // The daemon never removes its manifest. Until a daemon has actually
        // taken the Web companion, an unreadable or unreachable one is only a
        // stale file: the desktop keeps hosting locally. Once it is the owner,
        // losing it must not spawn a second copy.
        let probe = || {
            let client = TerminalDaemonClient::from_manifest_path(path)?
                .with_timeout(Duration::from_secs(2));
            if !client
                .addr()
                .parse::<std::net::SocketAddr>()
                .is_ok_and(|addr| addr.ip().is_loopback())
            {
                return Err(AppError::from("Web management requires a local daemon"));
            }
            let status = client.status()?;
            Ok((client, status))
        };
        let (client, status) = match probe() {
            Ok(found) => found,
            Err(error) if self.remote.is_some() => return Err(error),
            Err(error) => {
                tracing::debug!(%error, "daemon unavailable; Web stays on the desktop");
                return Ok(None);
            }
        };
        Ok(status
            .capabilities
            .iter()
            .any(|s| s == CAPABILITY)
            .then_some(client))
    }

    fn remote(&mut self, local: &WebChild, operation: Operation) -> AppResult<Option<Reply>> {
        let Some(client) = self.client()? else {
            self.remote = None;
            return Ok(None);
        };
        if matches!(
            operation,
            Operation::Start {} | Operation::Restart {} | Operation::Attach {}
        ) {
            // Query current eligibility before releasing an existing local child.
            if !client.web_companion(Operation::Status {})?.managed {
                self.remote = None;
                return Ok(None);
            }
            local.stop();
        }
        let reply = client.web_companion(operation)?;
        self.remote = reply.managed.then(|| client.addr().to_owned());
        Ok(reply.managed.then_some(reply))
    }
}

impl WebAccessLifecycle {
    fn lock(&self) -> std::sync::MutexGuard<'_, Link> {
        self.link.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self, settings: &WebAccessSettings) -> AppResult<WebAccessStatus> {
        let mut link = self.lock();
        if let Some(reply) = link.remote(&self.local, Operation::Status {})? {
            if reply.status.running || self.local.control_endpoint().is_none() {
                return Ok(reply.status);
            }
        }
        Ok(self.local.status(settings))
    }

    pub fn control_endpoint(&self) -> Option<(u16, String)> {
        self.local.control_endpoint().or_else(|| {
            self.lock()
                .remote(&self.local, Operation::Control {})
                .ok()??
                .control
        })
    }

    pub fn start(
        &self,
        paths: &AppPaths,
        resources: Option<&Path>,
        settings: &WebAccessSettings,
        expected: bool,
    ) -> AppResult<WebAccessStatus> {
        self.activate(paths, resources, settings, expected, Operation::Start {})
    }

    pub fn attach(
        &self,
        paths: &AppPaths,
        resources: Option<&Path>,
        settings: &WebAccessSettings,
        expected: bool,
    ) -> AppResult<WebAccessStatus> {
        self.activate(paths, resources, settings, expected, Operation::Attach {})
    }

    pub fn restart(
        &self,
        paths: &AppPaths,
        resources: Option<&Path>,
        settings: &WebAccessSettings,
        expected: bool,
    ) -> AppResult<WebAccessStatus> {
        self.activate(paths, resources, settings, expected, Operation::Restart {})
    }

    fn activate(
        &self,
        paths: &AppPaths,
        resources: Option<&Path>,
        settings: &WebAccessSettings,
        expected: bool,
        op: Operation,
    ) -> AppResult<WebAccessStatus> {
        let mut link = self.lock();
        if link.closed {
            return Err(AppError::from("Web management is shutting down"));
        }
        link.manifest = Some(paths.runtime_dir().join("daemon-manifest.json"));
        let operation = if settings.enabled {
            op
        } else {
            Operation::Stop {}
        };
        if !settings.enabled {
            self.local.stop();
        }
        if let Some(reply) = link.remote(&self.local, operation)? {
            link.stopped = !reply.status.running && reply.status.enabled;
            return Ok(reply.status);
        }
        link.stopped = false;
        if matches!(op, Operation::Restart {}) {
            self.local.restart(paths, resources, settings, expected)
        } else {
            self.local.start(paths, resources, settings, expected)
        }
    }

    pub fn stop(&self, settings: &WebAccessSettings) -> AppResult<WebAccessStatus> {
        let mut link = self.lock();
        self.local.stop();
        // Only record the stop once the owner confirmed it. A failed remote stop
        // leaves the daemon's child running, so it must not look stopped here.
        let reply = link.remote(&self.local, Operation::Stop {})?;
        link.stopped = true;
        if let Some(reply) = reply {
            return Ok(reply.status);
        }
        Ok(self.local.status(settings))
    }

    /// Desktop cleanup never requests the daemon to stop its independent child.
    pub fn shutdown_desktop(&self) {
        self.lock().closed = true;
        self.local.stop();
    }

    pub fn restart_if_daemon_changed(
        &self,
        paths: &AppPaths,
        resources: Option<&Path>,
        settings: &WebAccessSettings,
        expected: bool,
        addr: &str,
    ) -> AppResult<bool> {
        let link = self.lock();
        if !settings.enabled || link.stopped || link.closed || link.remote.as_deref() == Some(addr)
        {
            return Ok(false);
        }
        let remote = link.remote.is_some();
        if !remote && link.client()?.is_none() {
            return self
                .local
                .restart_if_daemon_changed(paths, resources, settings, expected, addr);
        }
        drop(link);
        self.attach(paths, resources, settings, expected)?;
        Ok(true)
    }

    pub fn settings_changed(
        &self,
        paths: &AppPaths,
        resources: Option<&Path>,
        old: &AppSettings,
        new: &AppSettings,
    ) -> AppResult<()> {
        if old.orchestrator.desktop_is_host() && new.orchestrator.desktop_is_host() {
            return Ok(());
        }
        if old.orchestrator.desktop_is_host() == new.orchestrator.desktop_is_host()
            && old.terminal.daemon_enabled == new.terminal.daemon_enabled
            && old.orchestrator.background.web == new.orchestrator.background.web
            && serde_json::to_value(&old.web_access).ok()
                == serde_json::to_value(&new.web_access).ok()
        {
            return Ok(());
        }
        if old.web_access.enabled && new.web_access.enabled && self.lock().stopped {
            return Ok(());
        }
        self.attach(
            paths,
            resources,
            &new.web_access,
            new.terminal.daemon_enabled,
        )?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "web_access_lifecycle_tests.rs"]
mod tests;
