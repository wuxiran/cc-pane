//! Per-user login registration only. The desktop bootstrap re-reads the saved
//! opt-in and connects to the daemon. Never start, stop or supervise it here.
use cc_panes_core::utils::{app_config_dir, AppError, AppResult, APP_DIR_NAME};
use std::path::Path;

pub(crate) const LOGIN_STARTUP_ARG: &str = "--background-startup";

const ENTRY_ID: &str = if cfg!(debug_assertions) {
    "com.ccpanes.dev.background"
} else {
    "com.ccpanes.app.background"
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
pub(crate) fn sync_login_startup(enabled: bool) -> AppResult<()> {
    sync_profile(enabled, ensure_default_login_profile(), || {
        let exe = enabled.then(login_executable).transpose()?;
        platform_sync(exe.as_deref())
    })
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
    AppError::from("A different login entry already uses the CC-Panes background name")
}

#[cfg(any(target_os = "macos", test))]
fn launch_agent(exe: &str) -> String {
    // The bootstrap exits once it has started the daemon. launchd must not
    // reap the rest of its process group when that happens.
    let xml = exe
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- Managed by CC-Panes: {ENTRY_ID} -->
<plist version="1.0">
<dict>
  <key>Label</key><string>{ENTRY_ID}</string>
  <key>ProgramArguments</key>
  <array><string>{xml}</string><string>{LOGIN_STARTUP_ARG}</string></array>
  <key>RunAtLoad</key><true/>
  <key>AbandonProcessGroup</key><true/>
</dict>
</plist>
"#
    )
}

#[cfg(any(target_os = "linux", test))]
fn desktop_entry(exe: &str) -> String {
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
        "[Desktop Entry]\n# Managed by CC-Panes: {ENTRY_ID}\nType=Application\nName=CC-Panes Background\nExec=\"{token}\" {LOGIN_STARTUP_ARG}\nTerminal=false\n"
    )
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn sync_file(path: &Path, desired: Option<String>) -> AppResult<()> {
    use std::fs;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => {
            let existing = fs::read_to_string(path)?;
            if desired.as_ref() == Some(&existing) {
                return Ok(());
            }
            let marker = format!("Managed by CC-Panes: {ENTRY_ID}");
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
fn platform_sync(exe: Option<&str>) -> AppResult<()> {
    let home = dirs::home_dir()
        .filter(|p| p.is_absolute())
        .ok_or("Missing user home directory")?;
    let path = home
        .join("Library/LaunchAgents")
        .join(format!("{ENTRY_ID}.plist"));
    sync_file(&path, exe.map(launch_agent))
}

#[cfg(target_os = "linux")]
fn platform_sync(exe: Option<&str>) -> AppResult<()> {
    let config = dirs::config_dir()
        .filter(|p| p.is_absolute())
        .ok_or("Missing XDG config directory")?;
    let path = config.join("autostart").join(format!("{ENTRY_ID}.desktop"));
    sync_file(&path, exe.map(desktop_entry))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn platform_sync(_: Option<&str>) -> AppResult<()> {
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
    current: Option<&str>,
    exe: Option<&str>,
    update: impl FnOnce(Option<&str>) -> AppResult<()>,
) -> AppResult<()> {
    if let Some(existing) = current {
        let suffix = format!("\" {LOGIN_STARTUP_ARG}");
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
    let desired = exe.map(|path| format!("\"{path}\" {LOGIN_STARTUP_ARG}"));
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
fn platform_sync(exe: Option<&str>) -> AppResult<()> {
    use windows::core::{w, HSTRING};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    };

    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name = HSTRING::from(ENTRY_ID);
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
    sync_run_entry(current.as_deref(), exe, |desired| {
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
mod tests {
    use super::*;
    use std::fs;

    #[cfg(target_os = "macos")]
    #[test]
    fn read_only_probe_tells_the_sealed_system_volume_from_a_writable_dir() {
        assert!(on_read_only_mount("/"));
        let dir = tempfile::tempdir().unwrap();
        assert!(!on_read_only_mount(dir.path().to_str().unwrap()));
        assert!(!on_read_only_mount("/nonexistent/cc-panes"));
    }

    #[test]
    fn macos_login_item_refuses_a_translocated_or_disk_image_executable() {
        let translocated = "/private/var/folders/x1/abc/T/AppTranslocation/0A1B-2C3D/d/CC-Panes.app/Contents/MacOS/cc-panes";
        let volume = "/Volumes/CC-Panes 0.13.10/CC-Panes.app/Contents/MacOS/cc-panes";
        for (exe, read_only) in [(translocated, false), (volume, true)] {
            let error = check_macos_stable_location(exe, |_| read_only).unwrap_err();
            assert_eq!(error.code(), Some("LOGIN_STARTUP_UNSTABLE_LOCATION"));
        }
        // A writable external disk under /Volumes is a stable install location.
        check_macos_stable_location(volume, |_| false).unwrap();
        for stable in [
            "/Applications/CC-Panes.app/Contents/MacOS/cc-panes",
            "/Users/me/Applications/CC-Panes.app/Contents/MacOS/cc-panes",
            "/Users/me/code/cc-pane/target/debug/cc-panes",
        ] {
            check_macos_stable_location(stable, |_| true).unwrap();
        }
    }

    #[test]
    fn only_the_default_profile_can_change_login_registration() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let default = home.join(APP_DIR_NAME);
        let custom = home.join("other-profile").join(APP_DIR_NAME);
        let reject_call = || -> AppResult<()> { panic!("must not touch login registration") };
        let denied =
            sync_profile(true, check_profile(Some(home), &custom), reject_call).unwrap_err();
        assert_eq!(denied.code(), Some("LOGIN_STARTUP_NONDEFAULT_PROFILE"));
        sync_profile(false, check_profile(Some(home), &custom), reject_call).unwrap();
        assert!(check_profile(None, &default).is_err());
        assert!(check_profile(Some(home), Path::new(APP_DIR_NAME)).is_err());
        let mut applied = 0;
        for enabled in [true, false] {
            sync_profile(enabled, check_profile(Some(home), &default), || {
                applied += 1;
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(applied, 2);
        assert!(!custom.exists() && !default.exists());
    }

    #[test]
    fn login_files_are_idempotent_and_removed_without_the_executable() {
        let root = tempfile::tempdir().unwrap();
        for (relative, render) in [
            (
                "Library/LaunchAgents/background.plist",
                launch_agent as fn(&str) -> String,
            ),
            ("autostart/background.desktop", desktop_entry),
        ] {
            let path = root.path().join(relative);
            sync_file(&path, None).unwrap();
            assert!(!path.parent().unwrap().exists());
            let sibling = path.with_extension("unrelated");
            let initial = render("/old/CC Panes");
            sync_file(&path, Some(initial.clone())).unwrap();
            fs::write(&sibling, "keep").unwrap();
            sync_file(&path, Some(initial.clone())).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), initial);
            let updated = render("/new/CC Panes");
            sync_file(&path, Some(updated.clone())).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), updated);
            sync_file(&path, None).unwrap();
            sync_file(&path, None).unwrap();
            assert!(!path.exists());
            assert_eq!(fs::read_to_string(sibling).unwrap(), "keep");
        }
    }

    #[test]
    fn refuses_unmanaged_files_and_directories() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("other.desktop");
        fs::write(&path, "[Desktop Entry]\nName=Other").unwrap();
        assert!(sync_file(&path, Some(desktop_entry("/app"))).is_err());
        assert!(sync_file(&path, None).is_err());
        assert!(sync_file(root.path(), None).is_err());
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            "[Desktop Entry]\nName=Other"
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_even_a_symlink_to_a_managed_entry() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("managed");
        let link = root.path().join("link");
        fs::write(&path, launch_agent("/app")).unwrap();
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(sync_file(&link, None).is_err());
        assert!(sync_file(&link, Some(launch_agent("/new"))).is_err());
        assert!(link.is_symlink());
        assert_eq!(fs::read_to_string(path).unwrap(), launch_agent("/app"));
    }

    #[test]
    fn launch_agent_has_two_literal_arguments_without_keepalive() {
        let body = launch_agent("/A & B/<用户>/CC Panes");
        assert!(body.contains("<string>/A &amp; B/&lt;用户&gt;/CC Panes</string><string>--background-startup</string>"));
        assert!(body.contains("<key>RunAtLoad</key><true/>"));
        assert!(body.contains("<key>AbandonProcessGroup</key><true/>"));
        assert!(!body.contains("KeepAlive"));
    }

    #[test]
    fn desktop_exec_quotes_both_escaping_layers_and_literal_percents() {
        let body = desktop_entry("/A B/$x/%f/\"slash\\end");
        assert!(body.contains(r#"Exec="/A B/\\$x/%%f/\\"slash\\\\end" --background-startup"#));
        assert!(body.contains("Terminal=false"));
    }

    #[test]
    fn uses_the_persistent_image_only_inside_its_mount() {
        let root = tempfile::tempdir().unwrap();
        let mount = root.path().join("mount");
        let image = root.path().join("CC Panes.AppImage");
        let inner = mount.join("usr/bin/cc-panes");
        assert_eq!(
            linux_executable(inner.clone(), Some(&mount), Some(&image)).unwrap(),
            image
        );
        assert!(linux_executable(inner, Some(&mount), None).is_err());
        let native = root.path().join("cc-panes");
        assert_eq!(
            linux_executable(native.clone(), Some(&mount), Some(&image)).unwrap(),
            native
        );
    }

    #[test]
    fn nsis_uninstall_matches_only_this_installations_full_run_command() {
        // Read the actual hook as text. Neither NSIS nor the registry is invoked.
        let source = include_str!("../../nsis/installer-hooks.nsh");
        let (before, uninstall) = source.split_once("!macro NSIS_HOOK_POSTUNINSTALL").unwrap();
        assert!(!before.contains("DeleteRegValue"));
        assert!(!uninstall.contains("StrCmpS $0"));
        let run =
            r#"HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${BUNDLEID}.background""#;
        let lines: Vec<_> = uninstall.lines().map(str::trim).collect();
        let read = format!("ReadRegStr $0 {run}");
        let delete = format!("DeleteRegValue {run}");
        let index = lines.iter().position(|line| *line == read).unwrap();
        assert!(lines[..index].contains(&"StrCmp $UpdateMode 1 ccpanes_keep_user_data"));
        assert_eq!(lines[index + 1], "IfErrors ccpanes_login_checked");
        let literal = lines[index + 2]
            // Case-insensitive: Windows paths compare without case.
            .strip_prefix("StrCmp $0 '")
            .unwrap()
            .strip_suffix("' 0 ccpanes_login_checked")
            .unwrap();
        assert_eq!(lines[index + 3], delete);
        assert_eq!(uninstall.matches("DeleteRegValue").count(), 1);
        assert!(lines[index + 4..].contains(&"ccpanes_login_checked:"));
        let dir = r"C:\Apps\A B\用户";
        let expected = literal
            .replace("$INSTDIR", dir)
            .replace("${MAINBINARYNAME}", "cc-panes");
        let installed = format!(r"{dir}\cc-panes.exe");
        let mut registered = String::new();
        sync_run_entry(None, Some(&installed), |command| {
            registered = command.unwrap().to_owned();
            Ok(())
        })
        .unwrap();
        assert_eq!(expected, registered);
        assert_ne!(expected, registered.replace(dir, r"D:\Apps\Other"));
        assert_ne!(expected, format!("{registered} --other"));
    }

    #[test]
    fn windows_run_is_idempotent_and_removes_only_a_managed_command() {
        // In-memory value only. Do not open the user's registry, even on Windows.
        let mut commands = Vec::new();
        let mut record = |value: Option<&str>| {
            commands.push(value.map(str::to_owned));
            Ok(())
        };
        let exe = r"C:\Program Files\用户\cc-panes.exe";
        let command = r#""C:\Program Files\用户\cc-panes.exe" --background-startup"#;
        sync_run_entry(None, None, &mut record).unwrap();
        sync_run_entry(None, Some(exe), &mut record).unwrap();
        sync_run_entry(Some(command), Some(exe), &mut record).unwrap();
        sync_run_entry(Some(command), None, &mut record).unwrap();
        assert!(sync_run_entry(Some("other.exe"), None, &mut record).is_err());
        assert!(sync_run_entry(Some("other.exe"), Some(exe), &mut record).is_err());
        let other = r#""C:\other.exe" --background-startup"#;
        assert!(sync_run_entry(Some(other), None, &mut record).is_err());
        let long = format!(r"C:\{}\cc-panes.exe", "a".repeat(261));
        assert!(sync_run_entry(None, Some(&long), &mut record).is_err());
        assert!(sync_run_entry(None, Some("bad\"path"), &mut record).is_err());
        assert_eq!(commands, [Some(command.to_owned()), None]);
    }
}
