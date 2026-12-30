//! Per-user login registration only. Two independent entries: one opens the
//! desktop app, the other only bootstraps the daemon (it re-reads the saved
//! opt-in first). Never start, stop or supervise anything here.
use cc_panes_core::services::LoginItem;
use cc_panes_core::utils::{app_config_dir, AppError, AppResult, APP_DIR_NAME};
use std::path::Path;

pub(crate) const LOGIN_STARTUP_ARG: &str = "--background-startup";
/// Marks a normal app launch that came from the login entry. The app ignores
/// it; it identifies our own registration when updating or removing it.
const LOGIN_APP_ARG: &str = "--login-launch";

struct LoginEntry {
    id: &'static str,
    arg: &'static str,
    #[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
    name: &'static str,
}

const BACKGROUND: LoginEntry = LoginEntry {
    id: if cfg!(debug_assertions) {
        "com.ccpanes.dev.background"
    } else {
        "com.ccpanes.app.background"
    },
    arg: LOGIN_STARTUP_ARG,
    name: "CC-Panes Background",
};

const APP: LoginEntry = LoginEntry {
    id: if cfg!(debug_assertions) {
        "com.ccpanes.dev.desktop"
    } else {
        "com.ccpanes.app.desktop"
    },
    arg: LOGIN_APP_ARG,
    name: "CC-Panes",
};

/// Call before opening settings in the login bootstrap as well as when
/// registering. A login item cannot reproduce a custom process environment.
pub(crate) fn ensure_default_login_profile() -> AppResult<()> {
    check_profile(dirs::home_dir().as_deref(), &app_config_dir())
}

fn check_profile(home: Option<&Path>, configured: &Path) -> AppResult<()> {
    // Compare paths only. Do not resolve links or inspect another profile.
    if home.is_some_and(|dir| dir.is_absolute() && dir.join(APP_DIR_NAME) == configured) {
        return Ok(());
    }
    Err(AppError::coded(
        "LOGIN_STARTUP_NONDEFAULT_PROFILE",
        "Login startup requires the default CC-Panes configuration directory. Custom CCPANES_CONFIG_DIR profiles are not supported.",
    ))
}

/// Call on an explicit setting change. Missing/default false needs no call.
pub(crate) fn sync_login_item(item: LoginItem, enabled: bool) -> AppResult<()> {
    let entry = match item {
        LoginItem::App => &APP,
        LoginItem::Background => &BACKGROUND,
    };
    sync_profile(enabled, ensure_default_login_profile(), || {
        let exe = enabled.then(login_executable).transpose()?;
        platform_sync(entry, exe.as_deref())
    })
}

/// Desktop boot: make the saved "open at login" choice real. Covers installs
/// that turned the switch on before it registered anything, and an app that has
/// moved since. Never removes an entry, and never points login at a dev build.
pub(crate) fn refresh_app_login_item(enabled: bool) {
    if !enabled || cfg!(debug_assertions) {
        return;
    }
    if let Err(error) = sync_login_item(LoginItem::App, true) {
        tracing::warn!(%error, "Cannot refresh the open-at-login entry");
    }
}

fn sync_profile(
    enabled: bool,
    profile: AppResult<()>,
    apply: impl FnOnce() -> AppResult<()>,
) -> AppResult<()> {
    if let Err(error) = profile {
        // A custom profile may clear its saved opt-in, but never remove the
        // default profile's registration.
        return if enabled { Err(error) } else { Ok(()) };
    }
    apply()
}

fn login_executable() -> AppResult<String> {
    let path = std::env::current_exe()?;
    #[cfg(target_os = "linux")]
    let path = linux_executable(
        path,
        std::env::var_os("APPDIR").as_deref().map(Path::new),
        std::env::var_os("APPIMAGE").as_deref().map(Path::new),
    )?;
    let path = dunce::simplified(&path);
    if !path.is_absolute() || !path.is_file() {
        return Err(AppError::from(
            "Cannot locate the CC-Panes login executable",
        ));
    }
    let text = path.to_str().ok_or("Login executable path is not UTF-8")?;
    if text.chars().any(char::is_control) {
        return Err(AppError::from("Invalid character in login executable path"));
    }
    #[cfg(target_os = "macos")]
    check_macos_stable_location(text, on_read_only_mount)?;
    Ok(text.to_owned())
}

/// Gatekeeper runs a quarantined app opened from Downloads or a DMG from a
/// randomized, read-only AppTranslocation mount that vanishes on logout (and
/// a DMG mount goes away when ejected). A login item pointing there would
/// silently stop working, so refuse to register until the app is moved.
/// Writable volumes under /Volumes (permanently mounted external disks) are
/// fine; disk images mount read-only.
#[cfg(any(target_os = "macos", test))]
fn check_macos_stable_location(exe: &str, read_only: impl Fn(&str) -> bool) -> AppResult<()> {
    let translocated = exe.contains("/AppTranslocation/");
    let disk_image = exe.starts_with("/Volumes/") && read_only(exe);
    if translocated || disk_image {
        return Err(AppError::coded(
            "LOGIN_STARTUP_UNSTABLE_LOCATION",
            "Login startup needs CC-Panes installed in a stable location. Move CC-Panes.app into /Applications, open it from there, then enable login startup again.",
        ));
    }
    Ok(())
}

/// Whether `path` lives on a read-only mount. Unknown counts as writable so a
/// failed probe never blocks registration on its own.
#[cfg(target_os = "macos")]
fn on_read_only_mount(path: &str) -> bool {
    let Ok(path) = std::ffi::CString::new(path) else {
        return false;
    };
    // SAFETY: `path` is NUL-terminated and `stat` is a valid out pointer.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::statvfs(path.as_ptr(), &mut stat) } == 0;
    ok && stat.f_flag & libc::ST_RDONLY != 0
}

#[cfg(any(target_os = "linux", test))]
fn linux_executable(
    current: std::path::PathBuf,
    app_dir: Option<&Path>,
    image: Option<&Path>,
) -> AppResult<std::path::PathBuf> {
    // Only the outer AppImage survives logout. Ignore inherited AppImage
    // metadata when launched from a different application.
    if app_dir.is_some_and(|dir| dir.is_absolute() && current.starts_with(dir)) {
        return image
            .filter(|path| path.is_absolute())
            .map(Path::to_owned)
            .ok_or_else(|| AppError::from("Cannot locate the original CC-Panes AppImage"));
    }
    Ok(current)
}

fn ownership_error() -> AppError {
    AppError::from("A different login entry already uses the CC-Panes name")
}

#[cfg(any(target_os = "macos", test))]
fn launch_agent(entry: &LoginEntry, exe: &str) -> String {
    let LoginEntry { id, arg, .. } = entry;
    // Interactive: launchd throttles CPU and I/O of jobs it treats as standard.
    // The bootstrap exits once it has started the daemon. launchd must not
    // reap the rest of its process group when that happens.
    let xml = exe
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- Managed by CC-Panes: {id} -->
<plist version="1.0">
<dict>
  <key>Label</key><string>{id}</string>
  <key>ProgramArguments</key>
  <array><string>{xml}</string><string>{arg}</string></array>
  <key>RunAtLoad</key><true/>
  <key>ProcessType</key><string>Interactive</string>
  <key>AbandonProcessGroup</key><true/>
</dict>
</plist>
"#
    )
}

#[cfg(any(target_os = "linux", test))]
fn desktop_entry(entry: &LoginEntry, exe: &str) -> String {
    let LoginEntry { id, arg, name } = entry;
    // The desktop entry parser unescapes backslashes before tokenizing Exec.
    // Quote exactly one executable token. Never pass it to a shell.
    let mut token = String::new();
    for c in exe.chars() {
        match c {
            '\\' => token.push_str(r"\\\\"),
            '"' | '$' | '`' => {
                token.push_str(r"\\");
                token.push(c);
            }
            '%' => token.push_str("%%"),
            _ => token.push(c),
        }
    }
    format!(
        "[Desktop Entry]\n# Managed by CC-Panes: {id}\nType=Application\nName={name}\nExec=\"{token}\" {arg}\nTerminal=false\n"
    )
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn sync_file(entry: &LoginEntry, path: &Path, desired: Option<String>) -> AppResult<()> {
    use std::fs;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => {
            let existing = fs::read_to_string(path)?;
            if desired.as_ref() == Some(&existing) {
                return Ok(());
            }
            let marker = format!("Managed by CC-Panes: {}", entry.id);
            if !existing.lines().nth(1).is_some_and(|line| {
                line == format!("# {marker}") || line == format!("<!-- {marker} -->")
            }) {
                return Err(ownership_error());
            }
        }
        Ok(_) => return Err(ownership_error()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if desired.is_none() {
                return Ok(());
            }
        }
        Err(e) => return Err(e.into()),
    }
    if let Some(contents) = desired {
        cc_panes_core::utils::atomic_file::write_atomic(path, contents)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn platform_sync(entry: &LoginEntry, exe: Option<&str>) -> AppResult<()> {
    let home = dirs::home_dir()
        .filter(|p| p.is_absolute())
        .ok_or("Missing user home directory")?;
    let path = home
        .join("Library/LaunchAgents")
        .join(format!("{}.plist", entry.id));
    sync_file(entry, &path, exe.map(|exe| launch_agent(entry, exe)))
}

#[cfg(target_os = "linux")]
fn platform_sync(entry: &LoginEntry, exe: Option<&str>) -> AppResult<()> {
    let config = dirs::config_dir()
        .filter(|p| p.is_absolute())
        .ok_or("Missing XDG config directory")?;
    let path = config
        .join("autostart")
        .join(format!("{}.desktop", entry.id));
    sync_file(entry, &path, exe.map(|exe| desktop_entry(entry, exe)))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn platform_sync(_: &LoginEntry, _: Option<&str>) -> AppResult<()> {
    Err(AppError::from(
        "Login startup is unsupported on this platform",
    ))
}

#[cfg(any(windows, test))]
fn windows_app_path(path: &str) -> bool {
    !path.contains('"')
        && !path.chars().any(char::is_control)
        && path
            .rsplit_once('\\')
            .is_some_and(|(_, name)| name.eq_ignore_ascii_case("cc-panes.exe"))
}

#[cfg(any(windows, test))]
fn sync_run_entry(
    entry: &LoginEntry,
    current: Option<&str>,
    exe: Option<&str>,
    update: impl FnOnce(Option<&str>) -> AppResult<()>,
) -> AppResult<()> {
    if let Some(existing) = current {
        let suffix = format!("\" {}", entry.arg);
        let known = existing
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix(&suffix))
            .is_some_and(windows_app_path);
        if !known {
            return Err(ownership_error());
        }
    }
    if exe.is_some_and(|path| !windows_app_path(path)) {
        return Err(AppError::from(
            "Unrecognized CC-Panes executable for Windows login",
        ));
    }
    let desired = exe.map(|path| format!("\"{path}\" {}", entry.arg));
    if desired
        .as_ref()
        .is_some_and(|cmd| cmd.encode_utf16().count() >= 260)
    {
        return Err(AppError::from("Windows login command is too long"));
    }
    if current == desired.as_deref() {
        return Ok(());
    }
    update(desired.as_deref())
}

#[cfg(windows)]
fn platform_sync(entry: &LoginEntry, exe: Option<&str>) -> AppResult<()> {
    use windows::core::{w, HSTRING};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    };

    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name = HSTRING::from(entry.id);
    let mut buf = [0u16; 261];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    // SAFETY: the buffer is writable for exactly 'bytes' bytes and both wide
    // strings live through the call. No owned registry handles are opened.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            &name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    let current = match status {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => None,
        ERROR_SUCCESS => {
            let units = &buf[..bytes as usize / 2];
            let text = units.strip_suffix(&[0]).ok_or_else(ownership_error)?;
            Some(String::from_utf16(text).map_err(|_| ownership_error())?)
        }
        err => return Err(std::io::Error::from_raw_os_error(err.0 as i32).into()),
    };
    sync_run_entry(entry, current.as_deref(), exe, |desired| {
        // SAFETY: only our named value is changed. REG_SZ includes the final
        // UTF-16 NUL in the byte count and the buffer lives through the call.
        let status = unsafe {
            if let Some(command) = desired {
                let data: Vec<u16> = command.encode_utf16().chain([0]).collect();
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key,
                    &name,
                    REG_SZ.0,
                    Some(data.as_ptr().cast()),
                    (data.len() * 2) as u32,
                )
            } else {
                RegDeleteKeyValueW(HKEY_CURRENT_USER, key, &name)
            }
        };
        if status == ERROR_SUCCESS
            || (desired.is_none() && matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND))
        {
            Ok(())
        } else {
            Err(std::io::Error::from_raw_os_error(status.0 as i32).into())
        }
    })
}

#[cfg(test)]
#[path = "background_startup_tests.rs"]
mod tests;
