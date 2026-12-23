//! 子进程安全封装 — 自动在 Windows 上隐藏控制台窗口
//!
//! std 版 [`no_window_command`] 随 PTY 层迁到 `cc-pty`（PTY 杀进程树要用），这里 re-export；
//! Tokio 版留在 core（cc-pty 不依赖 tokio）。

use std::ffi::OsStr;

pub use cc_pty::command::no_window_command;
#[cfg(windows)]
use cc_pty::command::CREATE_NO_WINDOW;

#[cfg(windows)]
fn apply_no_window_tokio(command: &mut tokio::process::Command) {
    command.creation_flags(CREATE_NO_WINDOW);
}

/// 创建不弹窗的 Tokio Command（Windows 自动设置 CREATE_NO_WINDOW）
#[cfg(windows)]
pub fn no_window_tokio_command(program: impl AsRef<OsStr>) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(program);
    apply_no_window_tokio(&mut command);
    command
}

#[cfg(not(windows))]
pub fn no_window_tokio_command(program: impl AsRef<OsStr>) -> tokio::process::Command {
    tokio::process::Command::new(program)
}

#[cfg(test)]
#[path = "command_tests.rs"]
mod tests;
