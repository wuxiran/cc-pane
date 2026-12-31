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
    let denied = sync_profile(true, check_profile(Some(home), &custom), reject_call).unwrap_err();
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
            launch_agent as fn(&LoginEntry, &str) -> String,
        ),
        ("autostart/background.desktop", desktop_entry),
    ] {
        let path = root.path().join(relative);
        sync_file(&APP, &path, None).unwrap();
        assert!(!path.parent().unwrap().exists());
        let sibling = path.with_extension("unrelated");
        let initial = render(&APP, "/old/CC Panes");
        sync_file(&APP, &path, Some(initial.clone())).unwrap();
        fs::write(&sibling, "keep").unwrap();
        sync_file(&APP, &path, Some(initial.clone())).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), initial);
        let updated = render(&APP, "/new/CC Panes");
        sync_file(&APP, &path, Some(updated.clone())).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), updated);
        sync_file(&APP, &path, None).unwrap();
        sync_file(&APP, &path, None).unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(sibling).unwrap(), "keep");
    }
}

#[test]
fn refuses_unmanaged_files_and_directories() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("other.desktop");
    fs::write(&path, "[Desktop Entry]\nName=Other").unwrap();
    assert!(sync_file(&APP, &path, Some(desktop_entry(&APP, "/app"))).is_err());
    assert!(sync_file(&APP, &path, None).is_err());
    assert!(sync_file(&APP, root.path(), None).is_err());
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
    fs::write(&path, launch_agent(&APP, "/app")).unwrap();
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert!(sync_file(&APP, &link, None).is_err());
    assert!(sync_file(&APP, &link, Some(launch_agent(&APP, "/new"))).is_err());
    assert!(link.is_symlink());
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        launch_agent(&APP, "/app")
    );
}

#[test]
fn launch_agent_has_two_literal_arguments_without_keepalive() {
    let body = launch_agent(&BACKGROUND, "/A & B/<用户>/CC Panes");
    assert!(body.contains(
        "<string>/A &amp; B/&lt;用户&gt;/CC Panes</string><string>--background-startup</string>"
    ));
    assert!(body.contains("<key>RunAtLoad</key><true/>"));
    assert!(body.contains("<key>AbandonProcessGroup</key><true/>"));
    assert!(!body.contains("KeepAlive"));
}

#[test]
fn desktop_exec_quotes_both_escaping_layers_and_literal_percents() {
    let body = desktop_entry(&BACKGROUND, "/A B/$x/%f/\"slash\\end");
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
    assert!(uninstall.contains("StrCmp $UpdateMode 1 ccpanes_keep_user_data"));
    assert_eq!(uninstall.matches("DeleteRegValue").count(), 2);
    let lines: Vec<_> = uninstall.lines().map(str::trim).collect();
    for (entry, suffix, done) in [
        (&BACKGROUND, "background", "ccpanes_login_checked"),
        (&APP, "desktop", "ccpanes_app_login_checked"),
    ] {
        assert!(entry.id.ends_with(&format!(".{suffix}")));
        let run = format!(
            r#"HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${{BUNDLEID}}.{suffix}""#
        );
        let read = format!("ReadRegStr $0 {run}");
        let index = lines.iter().position(|line| *line == read).unwrap();
        assert!(lines[..index].contains(&"StrCmp $UpdateMode 1 ccpanes_keep_user_data"));
        assert_eq!(lines[index + 1], format!("IfErrors {done}"));
        let literal = lines[index + 2]
            // Case-insensitive: Windows paths compare without case.
            .strip_prefix("StrCmp $0 '")
            .unwrap()
            .strip_suffix(&format!("' 0 {done}"))
            .unwrap();
        assert_eq!(lines[index + 3], format!("DeleteRegValue {run}"));
        assert!(lines[index + 4..].contains(&format!("{done}:").as_str()));
        let dir = r"C:\Apps\A B\用户";
        let expected = literal
            .replace("$INSTDIR", dir)
            .replace("${MAINBINARYNAME}", "cc-panes");
        let installed = format!(r"{dir}\cc-panes.exe");
        let mut registered = String::new();
        sync_run_entry(entry, None, Some(&installed), |command| {
            registered = command.unwrap().to_owned();
            Ok(())
        })
        .unwrap();
        assert_eq!(expected, registered);
        assert_ne!(expected, registered.replace(dir, r"D:\Apps\Other"));
        assert_ne!(expected, format!("{registered} --other"));
    }
}

#[test]
fn app_and_background_entries_never_touch_each_other() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("entry");
    sync_file(&APP, &path, Some(launch_agent(&APP, "/app"))).unwrap();
    assert!(sync_file(&BACKGROUND, &path, None).is_err());
    let app = r#""C:\cc-panes.exe" --login-launch"#;
    let reject = |_: Option<&str>| -> AppResult<()> { panic!("must not write") };
    assert!(sync_run_entry(&BACKGROUND, Some(app), None, reject).is_err());
    assert_ne!(APP.id, BACKGROUND.id);
    assert!(launch_agent(&APP, "/app").contains("<string>--login-launch</string>"));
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
    sync_run_entry(&BACKGROUND, None, None, &mut record).unwrap();
    sync_run_entry(&BACKGROUND, None, Some(exe), &mut record).unwrap();
    sync_run_entry(&BACKGROUND, Some(command), Some(exe), &mut record).unwrap();
    sync_run_entry(&BACKGROUND, Some(command), None, &mut record).unwrap();
    assert!(sync_run_entry(&BACKGROUND, Some("other.exe"), None, &mut record).is_err());
    assert!(sync_run_entry(&BACKGROUND, Some("other.exe"), Some(exe), &mut record).is_err());
    let other = r#""C:\other.exe" --background-startup"#;
    assert!(sync_run_entry(&BACKGROUND, Some(other), None, &mut record).is_err());
    let long = format!(r"C:\{}\cc-panes.exe", "a".repeat(261));
    assert!(sync_run_entry(&BACKGROUND, None, Some(&long), &mut record).is_err());
    assert!(sync_run_entry(&BACKGROUND, None, Some("bad\"path"), &mut record).is_err());
    assert_eq!(commands, [Some(command.to_owned()), None]);
}

#[test]
fn registered_target_round_trips_through_every_entry_format() {
    for exe in [
        "/Applications/CC-Panes.app/Contents/MacOS/cc-panes",
        "/A & B/<用户>/&lt;/CC Panes",
        "/A B/$x/%f/%%/\"slash\\end`",
    ] {
        for entry in [&APP, &BACKGROUND] {
            let agent = launch_agent(entry, exe);
            assert_eq!(launch_agent_target(entry, &agent).as_deref(), Some(exe));
            let desktop = desktop_entry(entry, exe);
            assert_eq!(desktop_entry_target(entry, &desktop).as_deref(), Some(exe));
        }
    }
    let exe = r"C:\Program Files\用户\cc-panes.exe";
    let command = format!("\"{exe}\" --login-launch");
    assert_eq!(run_entry_target(&APP, &command), Some(exe));
    assert_eq!(run_entry_target(&BACKGROUND, &command), None);
    assert_eq!(launch_agent_target(&APP, "<plist/>"), None);
    assert_eq!(desktop_entry_target(&APP, "[Desktop Entry]"), None);
}

#[test]
fn boot_refresh_registers_only_when_the_registered_copy_is_gone() {
    let root = tempfile::tempdir().unwrap();
    let installed = root.path().join("cc-panes");
    let target = installed.to_str().unwrap();
    assert!(needs_registration(None));
    assert!(needs_registration(Some(target)));
    fs::write(&installed, "").unwrap();
    assert!(!needs_registration(Some(target)));
}
