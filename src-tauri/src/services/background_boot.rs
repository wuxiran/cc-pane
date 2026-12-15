//! The login item only bootstraps an existing installation. It must never
//! invoke onboarding, open a webview, migrate a database, or replace a daemon.
use super::{background_startup::sync_login_startup, SettingsService, TerminalDaemonLifecycle};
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

pub(crate) fn save(service: &SettingsService, next: AppSettings) -> AppResult<()> {
    // Serialize a registration and its rollback relative to concurrent UI saves.
    static SAVE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = SAVE.lock().unwrap_or_else(|err| err.into_inner());
    let previous = service.get_settings();
    let old = previous.orchestrator.background.login_startup;
    let new = next.orchestrator.background.login_startup;
    save_with_registration(old, new, sync_login_startup, || {
        service.update_settings(next).map_err(AppError::from)
    })
}

fn save_with_registration(
    old: bool,
    new: bool,
    sync: impl Fn(bool) -> AppResult<()>,
    save: impl FnOnce() -> AppResult<()>,
) -> AppResult<()> {
    if old == new {
        return save();
    }
    sync(new)?;
    if let Err(error) = save() {
        if let Err(rollback) = sync(old) {
            return Err(AppError::from(format!("Failed to save background settings ({error}); login item rollback failed ({rollback})")));
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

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

    #[test]
    fn login_registration_is_explicit_and_rolled_back_on_save_failure() {
        let calls = RefCell::new(Vec::new());
        let register = |enabled| {
            calls.borrow_mut().push(enabled);
            Ok(())
        };
        save_with_registration(false, false, register, || Ok(())).unwrap();
        assert!(calls.borrow().is_empty());
        assert!(
            save_with_registration(false, true, register, || Err("cannot save".into())).is_err()
        );
        assert_eq!(&*calls.borrow(), &[true, false]);
        assert!(save_with_registration(
            true,
            false,
            |_| Err("denied".into()),
            || panic!("must not persist")
        )
        .is_err());
        save_with_registration(true, false, register, || Ok(())).unwrap();
        assert_eq!(&*calls.borrow(), &[true, false, false]);
    }
}
