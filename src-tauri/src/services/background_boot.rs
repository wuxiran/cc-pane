//! The login item only bootstraps an existing installation. It must never
//! invoke onboarding, open a webview, migrate a database, or replace a daemon.
use super::{SettingsService, TerminalDaemonLifecycle};
use crate::models::settings::AppSettings;
use crate::utils::{AppError, AppPaths, AppResult};
use std::path::PathBuf;

fn requested(settings: &AppSettings) -> bool {
    settings.orchestrator.background.login_startup
        && settings.terminal.daemon_enabled
        && settings.orchestrator.host == "auto"
        && !settings.orchestrator.desktop_is_host()
}

fn blocked() -> bool {
    std::env::var("CC_PANES_DAEMON_ORCHESTRATOR").is_ok_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off" | "no"
        )
    }) || (cfg!(target_os = "linux")
        && std::fs::read_to_string("/proc/sys/kernel/osrelease").is_ok_and(|value| {
            let name = value.to_ascii_lowercase();
            name.contains("microsoft") || name.contains("wsl")
        }))
}

// Tauri is not running yet. Only consider resources under the installed
// application's path, never a daemon under the login item's working directory.
fn resources() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    if cfg!(target_os = "macos") {
        Some(dir.join("../Resources"))
    } else if cfg!(target_os = "linux") {
        Some(dir.join("../lib").join(env!("CARGO_PKG_NAME")))
    } else {
        Some(dir.to_owned())
    }
}

pub(crate) fn run() -> AppResult<()> {
    super::background_startup::ensure_default_login_profile()?;
    let service = SettingsService::new();
    let prefs = service.get_settings();
    if !requested(&prefs) || blocked() {
        return Ok(());
    }
    let paths = AppPaths::new(prefs.general.data_dir);
    // A new profile requires the normal desktop migration first.
    if !paths.database_path().is_file() {
        return Err(AppError::from(
            "Open CC-Panes once to initialize the background service",
        ));
    }
    TerminalDaemonLifecycle::snapshot_orchestrator_host_args(&prefs.orchestrator);
    TerminalDaemonLifecycle::start_at_login(&paths, resources().as_deref(), service.config_path())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_requires_explicit_auto_and_enabled_daemon() {
        let mut prefs = AppSettings::default();
        assert!(!requested(&prefs));
        prefs.orchestrator.background.login_startup = true;
        assert!(!requested(&prefs));
        prefs.orchestrator.host = "auto".into();
        assert_eq!(requested(&prefs), !prefs.orchestrator.desktop_is_host());
        prefs.terminal.daemon_enabled = false;
        assert!(!requested(&prefs));
    }

}
