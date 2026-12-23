use super::*;
use serde_json::json;

const PLAIN: &str = r"C:\Users\吴\AppData\Local\cc-panes\binaries\cc-panes-cli-hook.exe";
const SPACED: &str = r"C:\Program Files\cc-panes\cc-panes-cli-hook.exe";

fn windows_command(path: &str) -> String {
    build_guarded_hook_command(Path::new(path), "session-end", HookCommandShell::Windows)
}

#[test]
fn posix_command_is_silent_when_the_binary_is_missing() {
    assert_eq!(
        build_guarded_hook_command(
            Path::new("/opt/CC Panes/it's-hook"),
            "session-end",
            HookCommandShell::Posix,
        ),
        "if [ -x '/opt/CC Panes/it'\\''s-hook' ]; then '/opt/CC Panes/it'\\''s-hook' session-end; fi"
    );
}

#[test]
fn windows_command_uses_no_shell_syntax_and_no_backslashes() {
    assert_eq!(
        windows_command(PLAIN),
        "C:/Users/吴/AppData/Local/cc-panes/binaries/cc-panes-cli-hook.exe session-end"
    );
    assert_eq!(
        windows_command(SPACED),
        "\"C:/Program Files/cc-panes/cc-panes-cli-hook.exe\" session-end"
    );
    assert_eq!(
        windows_command(r"\\?\D:\x\hook.exe"),
        "D:/x/hook.exe session-end"
    );
    for special in ["a b", "a&b", "a(b", "a'b", "a$b", "a;b", "a%b"] {
        assert!(windows_command(&format!(r"D:\{special}\hook.exe")).starts_with('"'));
    }
}

#[test]
fn claude_gets_a_direct_launch_only_when_the_path_needs_quotes() {
    let hook = |path: &str| claude_hook_invocation(Path::new(path), "turn-end");
    assert_eq!(hook(PLAIN).args, None);
    assert_eq!(
        hook(SPACED),
        ClaudeHookInvocation {
            command: "C:/Program Files/cc-panes/cc-panes-cli-hook.exe".into(),
            args: Some(vec!["turn-end".into()]),
            guarded: false,
        }
    );
    // Windows 上启动 WSL 会话时传进来的路径。
    let wsl = hook("/mnt/c/Program Files/cc-panes/cc-panes-cli-hook.exe");
    assert!(wsl.command.starts_with("if [ -x '/mnt/c/Program Files/"));
    assert_eq!(wsl.args, None);
    assert!(wsl.guarded);
}

#[test]
fn statusline_is_skipped_only_when_no_shell_can_run_it() {
    let line =
        |path: &str, bash: bool| claude_statusline_command(Path::new(path), "statusline", || bash);
    assert!(line(PLAIN, false).is_some());
    assert!(line("/opt/CC Panes/hook", false).is_some());
    assert!(line(SPACED, true).is_some());
    assert_eq!(line(SPACED, false), None);
}

#[test]
fn entry_command_includes_args() {
    assert_eq!(
        hook_entry_command(&json!({"command": "C:/a b/hook.exe", "args": ["turn-end"]})),
        Some("C:/a b/hook.exe turn-end".into())
    );
    assert_eq!(hook_entry_command(&json!({"type": "http"})), None);
}

#[test]
fn old_windows_commands_are_not_current() {
    for old in [
        r#"if exist "C:\x\cc-panes-cli-hook.exe" "C:\x\cc-panes-cli-hook.exe" session-end"#,
        r#""C:\x\cc-panes-cli-hook.exe" session-end"#,
    ] {
        assert!(!is_current_hook_command(old), "{old}");
    }
    assert_eq!(
        is_current_hook_command(&windows_command(PLAIN)),
        cfg!(windows)
    );
}

/// 在真实的 shell 里跑一遍，stdin 要原样到达程序。
#[cfg(windows)]
mod in_real_shells {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;
    use std::process::{Command, Output, Stdio};

    const INPUT: &[u8] = b"{\"session_id\":\"stdin-check\"}\r\n";

    /// `findstr` 当替身：原样回显含有子命令那个词的行。
    fn probe(dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let target = dir.join("cc-panes-cli-hook.exe");
        std::fs::copy(r"C:\Windows\System32\findstr.exe", &target).unwrap();
        target
    }

    fn feed(command: &mut Command) -> Output {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(INPUT).unwrap();
        child.wait_with_output().unwrap()
    }

    fn assert_received(name: &str, output: Output) {
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            r#"{"session_id":"stdin-check"}"#,
            "{name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn every_windows_shell_runs_the_command() {
        use std::os::windows::process::CommandExt;
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let bash = crate::git_bash::find();
        for (dir, spaced) in [("plain", false), ("with space", true)] {
            let line = build_guarded_hook_command(
                &probe(&root.join(dir)),
                "session_id",
                HookCommandShell::Windows,
            );
            if let Some(bash) = &bash {
                assert_received("bash", feed(Command::new(bash).arg("-c").arg(&line)));
            }
            let cmd = format!("/d /s /c \"{line}\"");
            assert_received("cmd", feed(Command::new("cmd.exe").raw_arg(cmd)));
            if !spaced && !line.starts_with('"') {
                let args = ["-NoProfile", "-NonInteractive", "-Command", line.as_str()];
                assert_received(
                    "powershell",
                    feed(Command::new("powershell.exe").args(args)),
                );
            }
        }
    }

    #[test]
    fn a_direct_launch_runs_from_a_folder_with_spaces() {
        let root = tempfile::tempdir().unwrap();
        let hook = claude_hook_invocation(&probe(&root.path().join("with space")), "session_id");
        let output = feed(Command::new(&hook.command).args(hook.args.expect("args")));
        assert_received("direct", output);
    }
}
