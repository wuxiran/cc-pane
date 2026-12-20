//! Claude 订阅额度的交接文件（issue #62）。
//!
//! Claude Code 只在 statusLine 命令的 stdin 里给出 `rate_limits`（5 小时 / 7 天两个窗口），
//! transcript、hook 都没有。CC-Panes 给本机 Claude 会话挂一个 `cc-panes-cli-hook statusline`，
//! 它把这段原样落到 `<数据目录>/runtime/claude-rate-limits/<PTY 会话 id>.json`，
//! 桌面端读文件显示。写方（hook 进程）和读方（桌面进程）共用这里的路径与格式。
//!
//! 额度按账号算：同一账号的多个会话里取最新的一份。账号用 `CLAUDE_CONFIG_DIR` 区分
//! （登录账号各有一个目录），没设就是默认账号。

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 用户自己的 statusLine 命令。CC-Panes 的 statusLine 写进 `--settings` 后会顶掉用户原来那个，
/// 所以把原命令经 settings 的 `env` 传给 hook，由 hook 原样转调，用户的状态栏照常显示。
pub const STATUSLINE_CHAIN_ENV: &str = "CC_PANES_STATUSLINE_CHAIN";

/// 启动选项：本机 hook 可执行文件路径。core 只在本机 Claude 会话里设置它；
/// 适配器见到它才往 `--settings` 里加 statusLine（WSL / SSH 里没有这个可执行文件）。
pub const CLAUDE_STATUSLINE_HOOK_OPTION: &str = "__ccpanesClaudeStatuslineHook";

/// hook 子命令名。
pub const STATUSLINE_SUBCOMMAND: &str = "statusline";

const RECORD_DIR: &str = "claude-rate-limits";

/// 一个会话最近一次收到的额度。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeRateLimitRecord {
    /// `CLAUDE_CONFIG_DIR`，默认账号为空串。
    pub account: String,
    /// 写入时间，epoch 毫秒。
    pub observed_at: i64,
    /// statusLine stdin 里的 `rate_limits` 原样保存，解析放在读方。
    pub rate_limits: serde_json::Value,
}

pub fn record_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("runtime").join(RECORD_DIR)
}

/// 会话 id 只允许常见字符，防止拼出目录外的路径。
pub fn record_path(data_dir: &Path, pty_session_id: &str) -> Option<PathBuf> {
    let valid = !pty_session_id.is_empty()
        && pty_session_id.len() <= 128
        && pty_session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    valid.then(|| record_dir(data_dir).join(format!("{pty_session_id}.json")))
}

pub fn write_record(
    data_dir: &Path,
    pty_session_id: &str,
    record: &ClaudeRateLimitRecord,
) -> anyhow::Result<()> {
    let path = record_path(data_dir, pty_session_id)
        .ok_or_else(|| anyhow::anyhow!("invalid session id for rate limit record"))?;
    crate::atomic_file::write_atomic(&path, serde_json::to_vec(record)?)
}

pub fn read_record(path: &Path) -> Option<ClaudeRateLimitRecord> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

#[cfg(test)]
#[path = "claude_rate_limits_tests.rs"]
mod tests;
