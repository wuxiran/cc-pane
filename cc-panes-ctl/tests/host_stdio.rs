//! `cc-panes-ctl mcp-host-stdio` 集成测试：真起二进制，环境按 WSL 侧写出的条目构造。

use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Child, Command, Output, Stdio};

use cc_panes_core::services::host_stdio_mcp::{HostStdioSpec, SPEC_ENV, SUBCOMMAND};

fn spawn(command: &str, args: &[&str], env: &[(&str, &str)]) -> Child {
    let spec = HostStdioSpec {
        command: command.to_string(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        env: env
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect::<BTreeMap<_, _>>(),
    };
    Command::new(env!("CARGO_BIN_EXE_cc-panes-ctl"))
        .arg(SUBCOMMAND)
        .env(SPEC_ENV, spec.encode().unwrap())
        .env("WSLENV", format!("{SPEC_ENV}/w"))
        .env("CCPANES_TEST_HOST_VAR", "from-host")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ctl")
}

fn finish(mut child: Child, input: &str) -> Output {
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    child.wait_with_output().unwrap()
}

#[cfg(unix)]
#[test]
fn relays_stdio_with_args_env_and_exit_code_intact() {
    let script = r#"printf '%s|%s|%s|%s|%s\n' "$1" "$2" "$API_KEY" "$CCPANES_HOST_STDIO_SPEC" "$WSLENV"; cat; exit 7"#;
    let child = spawn(
        "sh",
        &["-c", script, "sh", "say \"hi\" 'x'", "路径 & %A%"],
        &[("API_KEY", "${CCPANES_TEST_HOST_VAR}-${NOPE:-d}")],
    );
    let output = finish(child, "{\"jsonrpc\":\"2.0\"}\n");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "say \"hi\" 'x'|路径 & %A%|from-host-d||\n{\"jsonrpc\":\"2.0\"}\n"
    );
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stderr.is_empty());
}

/// 不理会 stdin EOF 的 server（及其子进程）在宽限期后被结束，不会成为孤儿。
#[cfg(unix)]
#[test]
fn server_ignoring_eof_is_terminated_after_the_grace_period() {
    let started = std::time::Instant::now();
    let output = finish(spawn("sh", &["-c", "sleep 60 & wait"], &[]), "");
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
    assert!(!output.status.success());
}

/// Windows：裸名解析到带空格 / 中文目录里的 `.cmd` 垫片，参数与 env 原样到达。
#[cfg(windows)]
#[test]
fn resolves_cmd_shims_and_keeps_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("工具 箱");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(
        bin.join("shim.cmd"),
        "@echo off\r\necho [%~1][%~2][%API_KEY%]\r\nexit /b 7\r\n",
    )
    .unwrap();
    let path = format!(
        "{};{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let child = spawn(
        "shim",
        &["a b", "c%PATHEXT%d"],
        &[("API_KEY", "v w"), ("PATH", &path)],
    );
    let output = finish(child, "");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "[a b][c%PATHEXT%d][v w]"
    );
    assert_eq!(output.status.code(), Some(7));
}

#[test]
fn spawn_failure_names_the_command_but_not_its_secrets() {
    let child = spawn(
        "ccpanes-no-such-program",
        &["--token", "s3cret-arg"],
        &[("API_KEY", "s3cret-env")],
    );
    let output = finish(child, "");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(127));
    assert!(stderr.contains("ccpanes-no-such-program"), "{stderr}");
    assert!(!stderr.contains("s3cret"), "{stderr}");
    assert!(output.stdout.is_empty());
}
