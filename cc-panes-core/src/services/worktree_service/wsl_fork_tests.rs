use super::*;

fn plan(guest_cwd: &str) -> ForkPlan {
    ForkPlan::new(guest_cwd.to_string())
}

#[cfg(unix)]
fn output(code: i32, stdout: &[u8], stderr: &[u8]) -> Output {
    use std::os::unix::process::ExitStatusExt;
    Output {
        status: std::process::ExitStatus::from_raw(code << 8),
        stdout: stdout.to_vec(),
        stderr: stderr.to_vec(),
    }
}

#[cfg(windows)]
fn output(code: i32, stdout: &[u8], stderr: &[u8]) -> Output {
    use std::os::windows::process::ExitStatusExt;
    Output {
        status: std::process::ExitStatus::from_raw(code as u32),
        stdout: stdout.to_vec(),
        stderr: stderr.to_vec(),
    }
}

#[test]
fn source_cwd_is_mapped_into_the_guest() {
    for (input, expected) in [
        ("/home/u/repo", "/home/u/repo"),
        ("/home/u/my repo/", "/home/u/my repo"),
        (r"D:\code\Repo", "/mnt/d/code/Repo"),
        (r"\\?\D:\code\Repo", "/mnt/d/code/Repo"),
        (r"\\wsl.localhost\Ubuntu\home\u\repo", "/home/u/repo"),
        (r"\\wsl$\ubuntu\home\u\repo", "/home/u/repo"),
        ("~", "~"),
        ("~/repo", "~/repo"),
    ] {
        assert_eq!(guest_source_cwd(input, "Ubuntu").unwrap(), expected);
    }
}

#[test]
fn source_cwd_outside_the_distro_is_rejected() {
    for input in [
        "",
        "relative",
        r"C:relative",
        r"\\server\share\repo",
        r"\\wsl.localhost\Debian\home\u\repo",
        "/home/u/re\npo",
        "~/re\npo",
    ] {
        let error = guest_source_cwd(input, "Ubuntu").unwrap_err();
        assert_eq!(error.code(), Some("FORK_INVALID_REQUEST"), "{input:?}");
    }
}

#[test]
fn guest_path_maps_back_to_a_launchable_host_path() {
    for (guest, host) in [
        (
            "/home/u/repo-worktrees/chat-1/sub",
            r"\\wsl.localhost\Ubuntu\home\u\repo-worktrees\chat-1\sub",
        ),
        (
            "/mnt/d/code/repo-worktrees/chat-1",
            r"D:\code\repo-worktrees\chat-1",
        ),
        ("/mnt/data/repo", r"\\wsl.localhost\Ubuntu\mnt\data\repo"),
    ] {
        assert_eq!(host_path(guest, "Ubuntu"), host);
        // 启动时会再换算回 guest，往返必须是同一个目录。
        assert_eq!(guest_source_cwd(host, "Ubuntu").unwrap(), guest);
    }
}

#[test]
fn names_follow_the_local_fork_convention() {
    let plan = plan("/repo");
    assert!(plan.name.starts_with("chat-"));
    assert_eq!(plan.branch, format!("fork/{}", plan.name));
    crate::utils::validate_worktree_name(&plan.name).unwrap();
}

#[test]
fn success_ignores_login_shell_noise() {
    let output = output(
        0,
        b"Welcome!\nstatus=FAILED\n@@ccpanes-fork:cwd=/home/u/r-worktrees/chat-1/a=b\n@@ccpanes-fork:status=OK\nbye\n",
        b"motd",
    );
    assert_eq!(
        parse_result(&output, "Ubuntu", &plan("/home/u/r")).unwrap(),
        "/home/u/r-worktrees/chat-1/a=b"
    );
}

#[test]
fn guest_failures_map_to_translatable_codes() {
    for (status, code) in [
        ("CWD_MISSING", EC::FORK_WSL_CWD_MISSING),
        ("GIT_MISSING", EC::FORK_WSL_GIT_MISSING),
        ("NOT_GIT_REPO", EC::FORK_WSL_NOT_GIT_REPO),
        ("NO_COMMIT", EC::FORK_WSL_NO_COMMIT),
        ("BRANCH_EXISTS", EC::FORK_WSL_BRANCH_EXISTS),
        ("TARGET_EXISTS", EC::FORK_WSL_TARGET_EXISTS),
        ("UNSUPPORTED_FILE", EC::FORK_WSL_UNSUPPORTED_FILE),
        ("TIMEOUT", EC::FORK_WSL_TIMEOUT),
        ("FAILED", EC::FORK_WSL_FAILED),
        // OK 却没给目录：按失败处理，不能带着空 cwd 去启动。
        ("OK", EC::FORK_WSL_FAILED),
    ] {
        let stdout = format!("{RESULT_MARK}detail=why\n{RESULT_MARK}status={status}\n");
        let error = parse_result(
            &output(1, stdout.as_bytes(), b""),
            "Ubuntu",
            &plan("/home/u/r"),
        )
        .unwrap_err();
        assert_eq!(error.code(), Some(code), "{status}");
    }
}

#[test]
fn incomplete_rollback_names_what_is_left() {
    let stdout = format!(
        "{RESULT_MARK}leftover=/home/u/r-worktrees/chat-1\n{RESULT_MARK}detail=disk full\n{RESULT_MARK}status=FAILED\n"
    );
    let error = parse_result(
        &output(1, stdout.as_bytes(), b""),
        "Ubuntu",
        &plan("/home/u/r"),
    )
    .unwrap_err();
    assert_eq!(error.code(), Some(EC::FORK_WSL_ROLLBACK_FAILED));
    let params = error.params().unwrap();
    assert_eq!(params["leftover"], "/home/u/r-worktrees/chat-1");
    assert_eq!(params["detail"], "disk full");
}

#[test]
fn wsl_exe_errors_are_reported_even_in_utf16() {
    let text = "There is no distribution with the supplied name.\r\nError code: Wsl/Service/WSL_E_DISTRO_NOT_FOUND\r\n";
    let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    for (stdout, stderr) in [(utf16.as_slice(), &b""[..]), (&b""[..], text.as_bytes())] {
        let error =
            parse_result(&output(1, stdout, stderr), "Gone", &plan("/home/u/r")).unwrap_err();
        assert_eq!(error.code(), Some(EC::FORK_WSL_UNAVAILABLE));
        assert!(error.message().contains("Gone"));
        assert!(error.params().unwrap()["detail"].ends_with("WSL_E_DISTRO_NOT_FOUND"));
    }
}

#[test]
fn host_timeout_names_the_branch_to_look_for() {
    let plan = plan("/home/u/r");
    let error = host_error(&std::io::ErrorKind::TimedOut.into(), "Ubuntu", &plan);
    assert_eq!(error.code(), Some(EC::FORK_WSL_NO_RESPONSE));
    assert_eq!(error.params().unwrap()["branch"], plan.branch);
}

/// 用本机 bash 真跑生成的脚本，喂法与 wsl.exe 相同（`bash -l -s` + stdin）。
#[cfg(unix)]
#[path = "wsl_fork_script_tests.rs"]
mod script;
