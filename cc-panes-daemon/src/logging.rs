//! daemon 的日志：标准错误 + `<data_dir>/logs/daemon.log`（轮转写盘见 `diagnostic_log`）。
use cc_panes_core::utils::diagnostic_log::{self, Console, LogGuard};
use std::io;
use std::path::{Path, PathBuf};

/// `RUST_LOG` 未设置时的默认过滤器。终端宿主已拆成独立 crate（`cc_pty`、
/// `cc_session_host`），tracing 默认 target 是模块路径，不列出来它们的 PTY 诊断与
/// observer / 退出钩子 panic 隔离日志会被整段过滤掉。
const DEFAULT_LOG_FILTER: &str =
    "cc_panes_daemon=info,cc_panes_core=info,cc_pty=info,cc_session_host=info";

pub fn init(data_dir: Option<&str>, runtime_dir: Option<&Path>) -> io::Result<LogGuard> {
    let root = data_dir
        .map(PathBuf::from)
        .or_else(|| runtime_dir.and_then(|p| p.parent().map(Path::to_path_buf)))
        .unwrap_or_else(|| PathBuf::from("."));
    let guard = diagnostic_log::init(DEFAULT_LOG_FILTER, Console::Stderr)?;
    guard.log_to(&root, "daemon.log");
    Ok(guard)
}

#[cfg(test)]
#[path = "logging_tests.rs"]
mod tests;
