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
        web_companion::{
            ownership_free, Operation, Reply, WebChild, CAPABILITY, LEGACY_CAPABILITY,
        },
        TerminalDaemonClient, TerminalDaemonManifest,
    },
    utils::{process_alive::process_alive, AppError, AppPaths, AppResult},
};

#[derive(Default)]
struct Link {
    manifest: Option<PathBuf>,
    remote: Option<String>,
    /// The pre-grant daemon (by address) confirmed to have stopped its own Web.
    legacy_retired: Option<String>,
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

/// What the manifest currently points at, as far as Web ownership goes.
enum Daemon {
    /// No usable daemon: the desktop hosts Web locally.
    None,
    /// A grant-aware daemon the desktop may delegate to.
    Current(TerminalDaemonClient),
    /// A pre-grant daemon. It may still run Web from the implicit default, so
    /// it is only ever asked to stop; the desktop hosts Web itself.
    Legacy(TerminalDaemonClient),
}

impl Link {
    fn client(&self, local: &WebChild) -> AppResult<Daemon> {
        let Some(path) = self.manifest.as_ref() else {
            return Ok(Daemon::None);
        };
        if !path.exists() && self.remote.is_none() {
            return Ok(Daemon::None);
        }
        let manifest = std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<TerminalDaemonManifest>(&raw).ok());
        let probe = || {
            let client = TerminalDaemonClient::from_manifest_path(path)?
                .with_timeout(Duration::from_secs(2));
            let status = client.status()?;
            Ok::<_, AppError>((client, status))
        };
        // The daemon cannot tell us who owns Web. The OS ownership lock can:
        // free, or held by our own child, means no daemon runs Web right now.
        let unknown = |reason: &str| {
            if local.control_endpoint().is_some() || path.parent().is_some_and(ownership_free) {
                Ok(Daemon::None)
            } else {
                Err(AppError::from(format!("Web ownership unknown: {reason}")))
            }
        };
        if manifest.as_ref().is_some_and(|m| !is_loopback(&m.addr)) {
            // Never manage a daemon outside this machine.
            return unknown("Web management requires a local daemon");
        }
        let (client, status) = match probe() {
            Ok(found) => found,
            // The daemon never removes its manifest. An unreadable file or a
            // dead process is only a stale leftover: host locally.
            Err(_)
                if self.remote.is_none()
                    && manifest.as_ref().is_none_or(|m| !process_alive(m.pid)) =>
            {
                return Ok(Daemon::None)
            }
            // A live (or reused) pid that does not answer, or an established
            // owner that stopped answering: never start a second copy.
            Err(error) => {
                return unknown(&format!(
                    "the background service is not responding ({})",
                    error.message()
                ))
            }
        };
        let has = |cap: &str| status.capabilities.iter().any(|s| s == cap);
        Ok(if has(CAPABILITY) {
            Daemon::Current(client)
        } else if has(LEGACY_CAPABILITY) {
            Daemon::Legacy(client)
        } else {
            Daemon::None
        })
    }

    fn remote(&mut self, local: &WebChild, operation: Operation) -> AppResult<Option<Reply>> {
        let client = match self.client(local)? {
            Daemon::None => {
                self.remote = None;
                return Ok(None);
            }
            Daemon::Legacy(client) => {
                // Release any copy a pre-grant daemon started on its own. Status
                // keeps retrying (and reporting failure) until that is confirmed.
                let addr = client.addr().to_owned();
                let retire = match operation {
                    Operation::Control {} => false,
                    Operation::Status {} => self.legacy_retired.as_deref() != Some(addr.as_str()),
                    _ => true,
                };
                if retire {
                    self.legacy_retired = None;
                    client.web_companion(Operation::Stop {})?;
                    self.legacy_retired = Some(addr);
                }
                self.remote = None;
                return Ok(None);
            }
            Daemon::Current(client) => client,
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
            // From here the daemon is the presumed owner: a lost reply must not
            // turn into a confirmed local state.
            self.remote = Some(client.addr().to_owned());
            local.stop();
        }
        let reply = client.web_companion(operation)?;
        self.remote = reply.managed.then(|| client.addr().to_owned());
        Ok(reply.managed.then_some(reply))
    }
}

fn is_loopback(addr: &str) -> bool {
    addr.parse::<std::net::SocketAddr>()
        .is_ok_and(|addr| addr.ip().is_loopback())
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
        self.activate_locked(&mut link, paths, resources, settings, expected, op)
    }

    /// The caller holds the lifecycle lock for the whole transition.
    fn activate_locked(
        &self,
        link: &mut Link,
        paths: &AppPaths,
        resources: Option<&Path>,
        settings: &WebAccessSettings,
        expected: bool,
        op: Operation,
    ) -> AppResult<WebAccessStatus> {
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
        // One guard for the whole transition: a concurrent Stop must either
        // finish before it or see (and stop) the restarted child.
        let mut link = self.lock();
        if !settings.enabled || link.stopped || link.closed || link.remote.as_deref() == Some(addr)
        {
            return Ok(false);
        }
        let remote = link.remote.is_some();
        if !remote && !matches!(link.client(&self.local)?, Daemon::Current(_)) {
            return self
                .local
                .restart_if_daemon_changed(paths, resources, settings, expected, addr);
        }
        self.activate_locked(
            &mut link,
            paths,
            resources,
            settings,
            expected,
            Operation::Attach {},
        )?;
        // A replacement that declines ownership leaves Web on the desktop, where
        // a reused child would still talk to the retired daemon.
        if link.remote.is_none() && !link.stopped && !link.closed {
            self.local
                .restart_if_daemon_changed(paths, resources, settings, expected, addr)?;
        }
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
