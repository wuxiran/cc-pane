use super::*;

#[test]
fn capture_keeps_both_ends_and_never_splits_characters() {
    let mut capture = Capture::default();
    capture.push(&vec![b'a'; KEEP - 1]);
    capture.push("中文".as_bytes());
    assert!(capture.text().ends_with("a中文"));
    capture.push(&vec![b'b'; KEEP * 2]);
    capture.push(b"end");
    let text = capture.text();
    assert!(text.starts_with("aaa") && text.ends_with("end"));
    assert!(text.contains("bytes omitted"));
    assert!(text.len() < KEEP * 2 + 100);
}

#[test]
fn output_starts_after_the_marker_line() {
    let output = "Welcome to gpu01!\nccp-1 4242 4242\nresult\n";
    assert_eq!(after_marker(output, "ccp-1"), Some("result\n"));
    assert_eq!(after_marker("ccp-1 77", "ccp-1"), Some(""));
    assert_eq!(after_marker("Welcome to gpu01!\n", "ccp-1"), None);
}

#[test]
fn the_remote_process_comes_from_the_marker_line() {
    let parse = |stdout: &str| RemoteProcess::parse(stdout, "ccp-1");
    assert_eq!(
        parse("motd\nccp-1 4242  4200\nout"),
        Some(RemoteProcess {
            pid: 4242,
            group: Some(4200)
        })
    );
    // Windows 只报 pid；ps 不可用时也没有进程组
    assert_eq!(
        parse("ccp-1 812\r\n"),
        Some(RemoteProcess {
            pid: 812,
            group: None
        })
    );
    for unusable in ["", "motd only", "ccp-1 \nout", "ccp-1 1 1", "ccp-1 x"] {
        assert_eq!(parse(unusable), None, "{unusable}");
    }
}

#[test]
fn only_unix_like_system_names_count_as_posix() {
    for windows in [
        "",
        "MINGW64_NT-10.0-19045\n",
        "MSYS_NT-10.0",
        "CYGWIN_NT-10.0",
    ] {
        assert!(is_windows_uname(windows), "{windows}");
    }
    for posix in ["Linux\n", "Darwin", "FreeBSD"] {
        assert!(!is_windows_uname(posix), "{posix}");
    }
}

#[test]
fn replacing_a_file_is_done_by_the_remote_system() {
    assert_eq!(
        replace_script(false, "/srv/it's.ccpanes-1", "/srv/it's"),
        r#"mv -f -- '/srv/it'\''s.ccpanes-1' '/srv/it'\''s'"#
    );
    let windows = replace_script(true, "/D:/work/a.txt.ccpanes-1", "/D:/work/a.txt");
    assert!(windows.contains(&ps_text(r"D:\work\a.txt.ccpanes-1")));
    assert!(windows.contains(&ps_text(r"D:\work\a.txt")));
    assert!(windows.contains("[IO.File]::Replace"));
}

#[test]
fn stopping_a_windows_command_ends_its_process_tree() {
    let script = RemoteProcess {
        pid: 812,
        group: None,
    }
    .kill_script(true);
    assert!(script.contains("taskkill /T /F /PID 812"));
}

/// 这几条在本机把脚本真的跑一遍：和远端一样经 `sh -c` 引导、脚本走 stdin。
#[cfg(unix)]
mod local {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Output, Stdio};

    fn bootstrap(login_shell: &str) -> Command {
        let mut command = Command::new("sh");
        command
            .args([
                "-c",
                POSIX_BOOTSTRAP
                    .strip_prefix("sh -c ")
                    .unwrap()
                    .trim_matches('\''),
            ])
            .env("SHELL", login_shell)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(login_shell: &str, payload: &str) -> Output {
        let mut child = bootstrap(login_shell).spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn text(bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes).into_owned()
    }

    #[test]
    fn our_own_scripts_never_go_through_the_login_shell() {
        // 登录 shell 坏掉（或是 fish / tcsh）也不影响 find、search、后台任务这些内部脚本
        let output = run(
            "/nonexistent/shell",
            &posix_payload("echo \"a b\" | cat; exit 3", Runner::Internal, "ccp-t"),
        );
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(after_marker(&text(&output.stdout), "ccp-t"), Some("a b\n"));
    }

    #[test]
    fn the_users_command_runs_in_the_login_shell_and_reads_no_stdin() {
        let script = "cd /tmp || exit 1\necho \"got $0\"; cat; exit 4";
        let payload = posix_payload(script, Runner::Login, "ccp-t");
        for shell in ["/bin/sh", "/bin/bash", "/bin/zsh", "/bin/tcsh", "/bin/dash"] {
            if !Path::new(shell).exists() {
                continue;
            }
            let output = run(shell, &payload);
            let stdout = text(&output.stdout);
            assert_eq!(output.status.code(), Some(4), "{shell}: {stdout}");
            let name = shell.rsplit('/').next().unwrap();
            let shown = after_marker(&stdout, "ccp-t-run").unwrap();
            assert!(
                shown.starts_with("got ") && shown.contains(name),
                "{shell}: {shown}"
            );
            assert!(RemoteProcess::parse(&stdout, "ccp-t").is_some());
        }
    }

    #[test]
    fn a_login_shell_that_never_runs_the_command_leaves_no_marker() {
        // 等同于登录配置里不加条件的 `exec zsh`：退出码是 0，但命令没有执行
        let output = run(
            "/usr/bin/true",
            &posix_payload("echo hi", Runner::Login, "ccp-t"),
        );
        assert!(output.status.success());
        assert_eq!(after_marker(&text(&output.stdout), "ccp-t-run"), None);
    }

    /// 停止脚本在远端由对方的 `sh` 执行，各家对 `kill` 参数的理解不一样：本机有哪种就测哪种。
    #[test]
    fn stopping_a_command_ends_its_whole_process_group() {
        let shells: [&[&str]; 4] = [&["sh"], &["dash"], &["bash"], &["busybox", "sh"]];
        let mut tested = 0;
        for shell in shells {
            let found = Command::new(shell[0])
                .args(&shell[1..])
                .args(["-c", "exit 0"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success());
            if found {
                stop_group_with(shell);
                tested += 1;
            }
        }
        assert!(tested > 0);
    }

    fn stop_group_with(shell: &[&str]) {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("child.pid");
        // 子进程不理会 TERM，要靠随后的 KILL
        let script = format!(
            "(trap '' TERM; echo $$ > /dev/null; sh -c 'echo $$ > {}; trap \"\" TERM; while :; do sleep 1; done') &\nsleep 300",
            pid_file.display()
        );
        let mut child = bootstrap("/bin/sh").process_group(0).spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(posix_payload(&script, Runner::Login, "ccp-t").as_bytes())
            .unwrap();
        drop(stdin);
        let mut stdout = child.stdout.take().unwrap();
        let mut seen = String::new();
        let process = loop {
            let mut buffer = [0u8; 256];
            let count = stdout.read(&mut buffer).unwrap();
            assert!(count > 0, "command ended early: {seen}");
            seen.push_str(&text(&buffer[..count]));
            if seen.contains("ccp-t-run") {
                break RemoteProcess::parse(&seen, "ccp-t").unwrap();
            }
        };
        assert_eq!(process.pid, child.id());
        assert_eq!(process.group, Some(child.id()));
        let started = Instant::now();
        while !pid_file.exists() {
            assert!(started.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(100));
        let grandchild = std::fs::read_to_string(&pid_file).unwrap();
        let alive = |pid: &str| {
            Command::new("kill")
                .args(["-0", pid.trim()])
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        };
        assert!(alive(&grandchild));

        // sshd 会马上回收结束的命令；这里也得边停边回收，否则 Linux 上留下的僵尸进程
        // 仍算在进程组里，停止脚本会一直等到超时
        let reaper = std::thread::spawn(move || child.wait().unwrap());
        let killed = Command::new(shell[0])
            .args(&shell[1..])
            .args(["-c", &process.kill_script(false)])
            .status()
            .unwrap();
        assert!(killed.success(), "{shell:?}");
        assert!(reaper.join().unwrap().code().is_none());
        assert!(!alive(&grandchild), "{shell:?}");
        // 已经不在了再停一次也算成功
        let again = Command::new(shell[0])
            .args(&shell[1..])
            .args(["-c", &process.kill_script(false)])
            .status()
            .unwrap();
        assert!(again.success(), "{shell:?}");
    }
}
