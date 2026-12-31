use super::*;

#[test]
fn edits_are_unique_and_keep_crlf() {
    assert_eq!(
        replace_text("a\nb\n", "a\nb", "c", false).unwrap(),
        ("c\n".into(), 1)
    );
    assert_eq!(
        replace_text("a\r\nb\r\n", "a\nb", "x\ny", false).unwrap().0,
        "x\r\ny\r\n"
    );
    assert_eq!(
        replace_text("a\r\n", "a", "x\ny", false).unwrap().0,
        "x\r\ny\r\n"
    );
    assert!(replace_text("aa", "a", "b", false).is_err());
    assert_eq!(
        replace_text("aa", "a", "b", true).unwrap(),
        ("bb".into(), 2)
    );
    assert!(replace_text("a", "z", "b", false).is_err());
    assert!(replace_text("a", "", "b", false).is_err());
}

#[test]
fn read_output_is_numbered_and_says_when_it_is_partial() {
    assert_eq!(numbered("a\nb\n", 1, 10), "1\ta\n2\tb\n");
    assert_eq!(numbered("a\nb\nc\n", 2, 1), "2\tb\n[lines 2-2 of 3]");
    assert_eq!(numbered("", 1, 10), "[empty file]");
    let long = "x".repeat(1000).repeat(1) + "\n";
    let text = numbered(&long.repeat(200), 1, 2000);
    assert!(text.len() < MAX_READ_OUTPUT + 2000);
    assert!(text.contains(" of 200]"));
}

#[test]
fn powershell_text_never_contains_the_original_quotes() {
    let quoted = ps_text("’; Remove-Item x; '");
    assert!(!quoted.contains("Remove-Item"));
}

#[test]
fn only_side_effect_free_tools_are_marked_read_only() {
    let root = RemoteRoot::new("/srv").unwrap();
    let tools = definitions(&root);
    let read_only: Vec<&str> = tools
        .as_array()
        .unwrap()
        .iter()
        .filter(|tool| tool["annotations"]["readOnlyHint"] == true)
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(read_only, ["read", "list", "find", "search", "job"]);
}

#[test]
fn edits_follow_the_line_ending_of_the_place_they_touch() {
    let mixed = "a\r\nb\r\nc\nd\n";
    // 多行匹配落在 LF 区段
    assert_eq!(
        replace_text(mixed, "c\nd", "x\ny", false).unwrap().0,
        "a\r\nb\r\nx\ny\n"
    );
    // 单行换成多行：LF 区段里不写进 CRLF，CRLF 区段里不写进 LF
    assert_eq!(
        replace_text(mixed, "c", "x\ny", false).unwrap().0,
        "a\r\nb\r\nx\ny\nd\n"
    );
    assert_eq!(
        replace_text(mixed, "b", "x\ny", false).unwrap().0,
        "a\r\nx\r\ny\r\nc\nd\n"
    );
    // 模型照着 CRLF 原文给出的 old_text 一样能匹配
    assert_eq!(
        replace_text(mixed, "a\r\nb", "z", false).unwrap().0,
        "z\r\nc\nd\n"
    );
    assert_eq!(
        replace_text("中\r\n文\n中\n", "中", "国", true).unwrap(),
        ("国\r\n文\n国\n".into(), 2)
    );
    assert!(replace_text("a\r\nb", "a\nb", "a\r\nb", false).is_err());
}

#[test]
fn only_utf8_text_may_be_overwritten() {
    assert!(is_utf8_text(b""));
    assert!(is_utf8_text("中文 text\n".as_bytes()));
    // 只读了开头，最后一个字符被切断不算错
    assert!(is_utf8_text(&"中文".as_bytes()[..4]));
    // GBK 的「中文」、UTF-16、带 NUL 的二进制
    assert!(!is_utf8_text(&[0xd6, 0xd0, 0xce, 0xc4, b'\n']));
    assert!(!is_utf8_text(&[0xff, 0xfe, b'a', 0]));
    assert!(!is_utf8_text(b"\x7fELF\0\0"));
}

#[test]
fn a_command_that_did_not_finish_is_a_failure() {
    let result = |outcome| ExecResult {
        outcome,
        stdout: "partial\n".into(),
        stderr: String::new(),
    };
    assert_eq!(
        report(&result(Outcome::Exited(0)), 5).unwrap(),
        "exit code: 0\npartial"
    );
    // 非零退出码照常交给模型判断
    assert!(report(&result(Outcome::Exited(3)), 5)
        .unwrap()
        .starts_with("exit code: 3"));
    let failure = |outcome| report(&result(outcome), 5).unwrap_err().to_string();
    let killed = failure(Outcome::Signaled("SEGV".into()));
    assert!(killed.contains("signal SEGV") && killed.contains("partial"));
    assert!(!killed.contains("exit code"));
    assert!(failure(Outcome::TimedOut { stopped: true }).contains("It was stopped"));
    assert!(failure(Outcome::TimedOut { stopped: false }).contains("may still be running"));
    assert!(failure(Outcome::Cancelled { stopped: true }).starts_with("Cancelled. It was stopped"));
}

/// 在本机把后台任务的启动脚本真的跑一遍。
#[cfg(unix)]
#[test]
fn background_jobs_keep_the_users_umask_and_record_how_they_ended() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let temp = tempfile::tempdir().unwrap();
    let sh = |script: &str, login_shell: &str| {
        Command::new("sh")
            .args(["-c", script])
            .env("TMPDIR", temp.path())
            .env("SHELL", login_shell)
            .output()
            .unwrap()
    };
    let start = |id: &str, command: &str, login_shell: &str| {
        let script = format!(
            "umask 022\n{}",
            posix_job_script(id, "cd /tmp || exit 1", command)
        );
        let output = sh(&script, login_shell);
        assert!(output.status.success(), "{output:?}");
        let log = String::from_utf8(output.stdout).unwrap().trim().to_string();
        let base = log.strip_suffix(".log").unwrap().to_string();
        let started = std::time::Instant::now();
        while !std::path::Path::new(&format!("{base}.exit")).exists() {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "job never ended"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let read = |ext: &str| std::fs::read_to_string(format!("{base}.{ext}")).unwrap();
        let (exit, log) = (read("exit"), read("log"));
        (base, exit, log)
    };

    let (base, exit, log) = start("aaaaaaaaaaaa", "umask; pwd -P; exit 7", "/bin/sh");
    assert_eq!(exit.trim(), "7");
    let mut lines = log.lines();
    assert_eq!(lines.next().unwrap().trim_start_matches('0'), "22");
    assert!(lines.next().unwrap().ends_with("/tmp"));
    // 任务目录仍然只有自己能进
    let dir = std::path::Path::new(&base).parent().unwrap();
    assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);

    // 登录 shell 没有执行命令（配置里 exec 到了别处）：不能记成退出码 0
    let (_, exit, log) = start("bbbbbbbbbbbb", "echo hi", "/usr/bin/true");
    assert_eq!(exit.trim(), "127");
    assert!(log.contains("did not run"));
}

/// 对着一个真的 sshd 把工具走一遍（信号、超时、取消、覆盖写、后台任务）。需要一个只为测试起的
/// sshd：`CCP_TEST_SSH=<端口>:<私钥路径> cargo test -p cc-panes-core against_a_real_sshd -- --ignored`
#[cfg(unix)]
#[test]
#[ignore = "needs a throwaway sshd on 127.0.0.1: CCP_TEST_SSH=<port>:<private key>"]
fn against_a_real_sshd() {
    use crate::services::{SshConnectionService, SshCredentialService};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    let target = std::env::var("CCP_TEST_SSH").expect("CCP_TEST_SSH=<port>:<private key>");
    let (port, key) = target.split_once(':').unwrap();
    let data = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    let connection = Arc::new(SshConnectionService::new(
        Arc::new(SshCredentialService::new_memory()),
        data.path().join("ssh-known-hosts"),
    ));
    let machine = serde_json::from_value(json!({
        "id": "m1", "name": "local", "host": "127.0.0.1", "port": port.parse::<u16>().unwrap(),
        "authMethod": "key", "identityFile": key, "createdAt": "", "updatedAt": "",
    }))
    .unwrap();
    let tools = RemoteTools::new(
        RemoteShell::new(connection, machine),
        RemoteRoot::new(root.to_str().unwrap()).unwrap(),
    );
    let call = |name: &str, args: Value| tools.call(name, &args, &Cancel::default());
    let run = |command: &str| call("run", json!({ "command": command }));
    let alive = |pid_file: &str| {
        let pid = std::fs::read_to_string(root.join(pid_file)).unwrap();
        std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    };

    assert_eq!(
        run("echo hi; pwd -P").unwrap(),
        format!("exit code: 0\nhi\n{}", root.display())
    );
    assert!(run("exit 3").unwrap().starts_with("exit code: 3"));

    // 被信号杀死不是成功
    let killed = run("echo before; kill -SEGV $$").unwrap_err().to_string();
    assert!(
        killed.contains("signal SEGV") && killed.contains("before"),
        "{killed}"
    );

    // 超时：远端的命令连同子进程一起结束
    let timed_out = call(
        "run",
        json!({ "command": "sh -c 'echo $$ > t.pid; sleep 300' & sleep 300", "timeout_seconds": 2 }),
    )
    .unwrap_err()
    .to_string();
    assert!(
        timed_out.contains("Timed out after 2s. It was stopped"),
        "{timed_out}"
    );
    assert!(!alive("t.pid"));

    // 取消（Esc）
    let cancel = Cancel::default();
    let started = std::time::Instant::now();
    let cancelled = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !root.join("c.pid").exists() {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(alive("c.pid"));
            cancel.cancel();
        });
        tools.call(
            "run",
            &json!({ "command": "sh -c 'echo $$ > c.pid; sleep 300' & sleep 300" }),
            &cancel,
        )
    })
    .unwrap_err()
    .to_string();
    assert!(
        cancelled.starts_with("Cancelled. It was stopped"),
        "{cancelled}"
    );
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(!alive("c.pid"));

    // 覆盖已有文件：权限照旧，经符号链接写到它指向的文件，不留临时文件
    std::fs::create_dir(root.join("bin")).unwrap();
    std::fs::write(root.join("bin/tool.sh"), "old\n").unwrap();
    std::fs::set_permissions(
        root.join("bin/tool.sh"),
        std::fs::Permissions::from_mode(0o750),
    )
    .unwrap();
    std::os::unix::fs::symlink("bin/tool.sh", root.join("link.sh")).unwrap();
    call("write", json!({ "path": "link.sh", "content": "new\n" })).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("bin/tool.sh")).unwrap(),
        "new\n"
    );
    let mode = root
        .join("bin/tool.sh")
        .metadata()
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o750);
    assert!(root
        .join("link.sh")
        .symlink_metadata()
        .unwrap()
        .is_symlink());
    call(
        "edit",
        json!({ "path": "bin/tool.sh", "old_text": "new", "new_text": "newer" }),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("bin/tool.sh")).unwrap(),
        "newer\n"
    );
    call(
        "write",
        json!({ "path": "deep/er/new.txt", "content": "fresh" }),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("deep/er/new.txt")).unwrap(),
        "fresh"
    );
    let leftovers = |dir: &str| {
        std::fs::read_dir(root.join(dir))
            .unwrap()
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().contains(".ccpanes-"))
    };
    assert!(!leftovers("") && !leftovers("bin") && !leftovers("deep/er"));

    // 不是 UTF-8 的文件：读的时候说明，写的时候拒绝
    std::fs::write(root.join("gbk.txt"), [0xd6, 0xd0, 0xce, 0xc4, b'\n']).unwrap();
    assert!(call("read", json!({ "path": "gbk.txt" }))
        .unwrap()
        .contains("not UTF-8"));
    assert!(call("write", json!({ "path": "gbk.txt", "content": "x" })).is_err());
    assert!(call(
        "edit",
        json!({ "path": "gbk.txt", "old_text": "x", "new_text": "y" })
    )
    .is_err());
    assert_eq!(std::fs::read(root.join("gbk.txt")).unwrap().len(), 5);

    // 内部脚本
    assert_eq!(
        call("find", json!({ "glob": "*.txt" }))
            .unwrap()
            .lines()
            .count(),
        2
    );
    let found = call("search", json!({ "pattern": "fre+sh" })).unwrap();
    assert!(
        found.contains("new.txt") && found.contains("fresh"),
        "{found}"
    );

    // 后台任务：umask 与优先级和前台一致
    let foreground = run("umask; ps -o nice= -p $$").unwrap();
    let started = call(
        "run",
        json!({ "command": "umask; ps -o nice= -p $$", "background": true }),
    )
    .unwrap();
    let id = started
        .lines()
        .next()
        .unwrap()
        .rsplit(' ')
        .next()
        .unwrap()
        .to_string();
    let state = loop {
        let state = call("job", json!({ "id": id })).unwrap();
        if !state.contains("state: running") {
            break state;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(state.contains("state: exited with code 0"), "{state}");
    let words = |text: &str| -> Vec<String> {
        let words: Vec<&str> = text.split_whitespace().collect();
        words[words.len() - 2..]
            .iter()
            .map(|word| word.to_string())
            .collect()
    };
    assert_eq!(words(&state), words(&foreground), "{state}\n{foreground}");
    let job = call(
        "run",
        json!({ "command": "sh -c 'echo $$ > j.pid; sleep 300'", "background": true }),
    )
    .unwrap();
    let id = job
        .lines()
        .next()
        .unwrap()
        .rsplit(' ')
        .next()
        .unwrap()
        .to_string();
    while !root.join("j.pid").exists() {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(call("stop_job", json!({ "id": id }))
        .unwrap()
        .contains("stopped"));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!alive("j.pid"));
}
