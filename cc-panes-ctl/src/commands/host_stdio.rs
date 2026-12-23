//! `cc-panes-ctl mcp-host-stdio`：WSL 里的 Claude 经 interop 起它，由它在 Windows 侧跑宿主
//! stdio MCP server。协议与取舍见 `cc_panes_core::services::host_stdio_mcp`。
//!
//! stdout / stderr 直接继承；stdin 由本进程转发——guest 侧退出时只能看到 stdin EOF，
//! 不理会 EOF 的 server 在宽限期后连同子孙一起结束，不留孤儿进程。

use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::time::Duration;

use cc_panes_core::services::host_stdio_mcp::{HostStdioSpec, SPEC_ENV};
use cc_panes_core::services::process_guard::{self, ProcessGuard};
use cc_panes_core::utils::no_window_command;

use super::run::EXIT_SPAWN_FAILED;
use crate::cli::CliExit;

/// stdin 关闭后留给 server 自己退出的时间。
const EXIT_GRACE: Duration = Duration::from_secs(3);

pub(crate) fn run() -> Result<(), CliExit> {
    let raw = std::env::var(SPEC_ENV)
        .map_err(|_| CliExit::argument(format!("mcp-host-stdio 需要环境变量 {SPEC_ENV}")))?;
    let spec = HostStdioSpec::decode(&raw).map_err(CliExit::argument)?;
    // 报错只用展开前的命令名：展开后的值可能来自密钥变量
    let label = spec.command.clone();
    let spawn_error = |error: String| CliExit {
        code: EXIT_SPAWN_FAILED,
        message: format!("无法启动 MCP server `{label}`: {error}"),
    };

    let spec = spec.expand(&|name| std::env::var(name).ok());
    let cwd = child_cwd(std::env::current_dir().ok(), dirs::home_dir());
    let mut command = build_command(&spec, cwd.as_deref());
    process_guard::configure_command(&mut command);
    let mut child = command
        .spawn()
        .map_err(|error| spawn_error(error.to_string()))?;
    let guard = match ProcessGuard::attach(&child) {
        Ok(guard) => guard,
        Err(error) => {
            let _ = child.kill();
            return Err(spawn_error(error.to_string()));
        }
    };
    let stdin = child.stdin.take().expect("stdin is piped");
    std::thread::Builder::new()
        .name("mcp-host-stdin".into())
        .spawn(move || forward_stdin(stdin, guard))
        .map_err(|error| spawn_error(error.to_string()))?;

    match child.wait().map(|status| status.code().unwrap_or(1)) {
        Ok(0) => Ok(()),
        Ok(code) => Err(CliExit::silent(code)),
        Err(error) => Err(spawn_error(error.to_string())),
    }
}

/// 转发到 EOF（或 server 关掉自己的 stdin），宽限期后结束整棵进程树。
/// server 先退出时主线程直接结束进程，这里不会走到最后。
fn forward_stdin(mut stdin: ChildStdin, guard: ProcessGuard) {
    let _ = std::io::copy(&mut std::io::stdin().lock(), &mut stdin);
    drop(stdin);
    std::thread::sleep(EXIT_GRACE);
    guard.kill_tree();
}

fn build_command(spec: &HostStdioSpec, cwd: Option<&Path>) -> Command {
    let mut command = no_window_command(resolve_command(spec, cwd));
    command
        .args(&spec.args)
        .env_remove(SPEC_ENV)
        .env_remove("WSLENV")
        .envs(&spec.env)
        .stdin(Stdio::piped());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command
}

/// Windows 上按 PATH × PATHEXT 找到真实文件：`npx` 是 `.cmd`，`CreateProcess` 找不到裸名；
/// 带上扩展名后由标准库负责批处理参数的转义。解析不到就原样返回，让系统报错。
fn resolve_command(spec: &HostStdioSpec, cwd: Option<&Path>) -> PathBuf {
    #[cfg(windows)]
    {
        let path = spec
            .env
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
            .map(|(_, value)| value.clone())
            .or_else(|| std::env::var("PATH").ok())
            .unwrap_or_default();
        let pathext = std::env::var("PATHEXT").unwrap_or_default();
        let cwd = cwd.unwrap_or(Path::new("."));
        if let Some(found) = super::run::resolve_program(&spec.command, &path, &pathext, cwd) {
            return found;
        }
    }
    #[cfg(not(windows))]
    let _ = cwd;
    PathBuf::from(&spec.command)
}

/// guest 自己文件系统里的目录过来是 `\\wsl.localhost\…`，cmd.exe 不支持 UNC 当前目录，
/// 换成用户目录；`/mnt/<盘符>` 下的项目过来就是普通盘符路径，照用。
fn child_cwd(current: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    match current {
        Some(dir) if !dir.to_string_lossy().starts_with(r"\\") => Some(dir),
        _ => home,
    }
}

#[cfg(test)]
#[path = "host_stdio_tests.rs"]
mod tests;
