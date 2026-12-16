//! 子进程辅助：不弹窗、超时、WSL stdin 脚本

#[cfg(windows)]
use std::path::Path;
use std::time::Duration;

/// 创建不弹窗的 Command（Windows 自动设置 CREATE_NO_WINDOW）
///
/// 独立于 cc-panes-core，避免循环依赖。
pub fn no_window_command(program: &str) -> std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new(program);
        cmd.creation_flags(0x08000000);
        cmd
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new(program)
    }
}

/// Run a script in a WSL distribution through bash stdin and optionally forward
/// environment values with `WSLENV`.
///
/// WSL's Windows-to-Linux argv conversion can corrupt shell syntax. Keeping
/// the script on stdin avoids that translation boundary; `/u` forwards the
/// small set of required values without embedding them in an argv payload.
#[cfg(windows)]
pub fn run_wsl_script_via_stdin(
    wsl_path: &Path,
    distro: &str,
    script: &str,
    envs: &[(&str, &str)],
) -> Option<std::process::Output> {
    use std::io::Write as _;
    use std::process::Stdio;

    let mut command = no_window_command(&wsl_path.to_string_lossy());
    command.args(["-d", distro, "bash", "-l", "-s"]);
    if !envs.is_empty() {
        let forwarded = envs
            .iter()
            .map(|(name, _)| format!("{name}/u"))
            .collect::<Vec<_>>()
            .join(":");
        // Append rather than replace a user-provided forwarding map.
        let wslenv = match std::env::var("WSLENV") {
            Ok(existing) if !existing.is_empty() => format!("{existing}:{forwarded}"),
            _ => forwarded,
        };
        for (name, value) in envs {
            command.env(name, value);
        }
        command.env("WSLENV", wslenv);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(script.as_bytes()).ok()?;
    let output = child.wait_with_output().ok()?;
    output.status.success().then_some(output)
}

/// 带超时执行子进程，返回 stdout（超时或失败返回 None）
///
/// 使用轮询方案，能正确 kill 超时进程，避免僵尸进程。
/// 同时关闭 stdin（`Stdio::null()`），防止子进程因等待输入而卡住。
pub fn run_with_timeout(
    cmd: &std::path::Path,
    args: &[String],
    timeout: Duration,
) -> Option<String> {
    run_with_timeout_env(cmd, args, timeout, &[])
}

/// 同 `run_with_timeout`，附加环境变量注入（守卫/去干扰类 env）。
pub fn run_with_timeout_env(
    cmd: &std::path::Path,
    args: &[String],
    timeout: Duration,
    envs: &[(&str, &str)],
) -> Option<String> {
    let mut cmd = no_window_command(&cmd.to_string_lossy());
    cmd.args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .stdin(std::process::Stdio::null());
    for (key, value) in envs {
        cmd.env(key, value);
    }

    let mut child = cmd.spawn().ok()?;

    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => {
                let mut stdout = String::new();
                if let Some(mut out) = child.stdout.take() {
                    use std::io::Read;
                    let _ = out.read_to_string(&mut stdout);
                }
                return Some(stdout.trim().to_string());
            }
            Ok(None) => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
}
