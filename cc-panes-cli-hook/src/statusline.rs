//! Claude statusLine 命令（issue #62）。
//!
//! Claude Code 每次刷新状态栏都会把一份 JSON 写进这个命令的 stdin，订阅用户的里面带
//! `rate_limits`（5 小时 / 7 天窗口的已用百分比与重置时间）。这里做两件事：
//! 1. 把 `rate_limits` 落到数据目录，桌面端据此显示额度；
//! 2. 用户原来配了 statusLine 的话，把同一份 stdin 交给它，原样输出它的结果。
//!
//! 两件事互不影响：记录失败不影响状态栏，用户命令失败也不影响记录。这个命令不向
//! stdout 写任何自己的东西，没有用户命令时状态栏就是空的。

use std::io::{Read, Write};
use std::process::{Command, Stdio};

use cc_cli_adapters::claude_rate_limits::{
    write_record, ClaudeRateLimitRecord, STATUSLINE_CHAIN_ENV,
};

use crate::common::env::optional_env;

pub fn run() {
    let mut raw = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut raw);
    record_rate_limits(&raw);
    if let Some(command) = optional_env(STATUSLINE_CHAIN_ENV) {
        let code = run_chained(&command, &raw);
        std::process::exit(code);
    }
}

fn record_rate_limits(raw: &[u8]) {
    let (Some(data_dir), Some(session_id)) = (
        optional_env("CC_PANES_DATA_DIR"),
        optional_env("CC_PANES_PTY_SESSION_ID"),
    ) else {
        return;
    };
    let Some(record) = build_record(
        raw,
        std::env::var("CLAUDE_CONFIG_DIR").unwrap_or_default(),
        chrono::Utc::now().timestamp_millis(),
    ) else {
        return;
    };
    let _ = write_record(std::path::Path::new(&data_dir), &session_id, &record);
}

/// stdin 没有可用的 `rate_limits`（API key 用户、首个响应之前）时返回 None。
pub(crate) fn build_record(
    raw: &[u8],
    account: String,
    observed_at: i64,
) -> Option<ClaudeRateLimitRecord> {
    let payload: serde_json::Value = serde_json::from_slice(raw).ok()?;
    let rate_limits = payload.get("rate_limits")?;
    let has_window = rate_limits.as_object()?.values().any(|window| {
        window
            .get("used_percentage")
            .is_some_and(serde_json::Value::is_number)
    });
    has_window.then(|| ClaudeRateLimitRecord {
        account,
        observed_at,
        rate_limits: rate_limits.clone(),
    })
}

/// 执行用户的 statusLine 命令，stdout / stderr 直接交给 Claude。
fn run_chained(command: &str, stdin: &[u8]) -> i32 {
    let mut child = match shell_command(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return 1,
    };
    if let Some(mut pipe) = child.stdin.take() {
        let _ = pipe.write_all(stdin);
    }
    child
        .wait()
        .ok()
        .and_then(|status| status.code())
        .unwrap_or(1)
}

/// 与 Claude Code 自己执行 statusLine 的方式一致：有 Git Bash 用 Git Bash，没有才用 PowerShell。
#[cfg(windows)]
fn shell_command(command: &str) -> Command {
    if let Some(bash) = cc_cli_adapters::git_bash::find() {
        let mut cmd = Command::new(bash);
        cmd.arg("-c").arg(command);
        return cmd;
    }
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", command]);
    cmd
}

#[cfg(not(windows))]
fn shell_command(command: &str) -> Command {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(command);
    cmd
}

#[cfg(test)]
#[path = "statusline_tests.rs"]
mod tests;
