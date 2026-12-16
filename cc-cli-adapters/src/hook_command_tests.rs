use super::*;
#[cfg(windows)]
use std::path::PathBuf;

#[test]
fn guarded_hook_command_is_silent_when_binary_is_missing() {
    let posix = build_guarded_hook_command(
        Path::new("/opt/CC Panes/it's-hook"),
        "session-end",
        HookCommandShell::Posix,
    );
    assert_eq!(
        posix,
        "if [ -x '/opt/CC Panes/it'\\''s-hook' ]; then '/opt/CC Panes/it'\\''s-hook' session-end; fi"
    );

    let windows = build_guarded_hook_command(
        Path::new(r"C:\Program Files\CC-Panes\cc-panes-cli-hook.exe"),
        "session-end",
        HookCommandShell::Windows,
    );
    assert_eq!(
        windows,
        r#"if exist "C:\Program Files\CC-Panes\cc-panes-cli-hook.exe" "C:\Program Files\CC-Panes\cc-panes-cli-hook.exe" session-end"#
    );
    assert!(is_guarded_hook_command(&windows));
    assert!(!is_guarded_hook_command(
        r#"cmd.exe /D /C if exist "C:\Program Files\CC-Panes\cc-panes-cli-hook.exe" "C:\Program Files\CC-Panes\cc-panes-cli-hook.exe" session-end"#
    ));
}

#[cfg(windows)]
#[test]
fn windows_hook_command_passes_json_stdin_without_nested_shell() {
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    let probe = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
        .join("findstr.exe");
    assert!(
        probe.is_file(),
        "test probe is missing: {}",
        probe.display()
    );

    let command = build_guarded_hook_command(&probe, "session_id", HookCommandShell::Windows);
    assert!(
        !command.starts_with("cmd.exe "),
        "hook must not add a nested shell"
    );

    let mut child = Command::new("cmd.exe")
        .args(["/D", "/S", "/C"])
        .raw_arg(&command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"{\"session_id\":\"stdin-check\"}\r\n")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "hook command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        r#"{"session_id":"stdin-check"}"#,
        "command={command:?} stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
}
