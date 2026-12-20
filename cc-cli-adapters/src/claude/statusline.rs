//! 给本机 Claude 会话挂 CC-Panes 的 statusLine，用来拿订阅额度（issue #62，
//! 见 [`crate::claude_rate_limits`]）。
//!
//! `--settings` 里的 statusLine 会顶掉用户自己的，所以先按 Claude 的优先级找出本来会生效的
//! 那个（本次 `--settings` 片段 → 项目 `settings.local.json` → 项目 `settings.json` →
//! 用户 `settings.json`），把它的命令交给 hook 转调，其余字段（padding 等）原样保留。

use super::ClaudeAdapter;
use crate::claude_rate_limits::{
    CLAUDE_STATUSLINE_HOOK_OPTION, STATUSLINE_CHAIN_ENV, STATUSLINE_SUBCOMMAND,
};
use crate::CliAdapterContext;
use crate::{build_guarded_hook_command, HookCommandShell};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// 要写进 `--settings` 的 statusLine，以及要转调的用户命令。
#[derive(Debug, PartialEq)]
pub(super) struct StatuslineInjection {
    pub status_line: Value,
    pub chain: Option<String>,
}

impl StatuslineInjection {
    pub(super) fn apply(self, settings: &mut Map<String, Value>) {
        settings.insert("statusLine".to_string(), self.status_line);
        if let Some(chain) = self.chain {
            let env = settings
                .entry("env")
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(env) = env.as_object_mut() {
                env.insert(STATUSLINE_CHAIN_ENV.to_string(), Value::String(chain));
            }
        }
    }
}

impl ClaudeAdapter {
    /// 本次没传 hook 路径（WSL / SSH / 找不到可执行文件）时返回 None，什么都不改。
    /// `overlay` 是本次 `--settings` 片段，里面若有 statusLine 会被取出来改由 hook 转调。
    pub(super) fn ccpanes_statusline(
        ctx: &CliAdapterContext,
        overlay: &mut Map<String, Value>,
    ) -> Option<StatuslineInjection> {
        let hook = ctx
            .adapter_options
            .get(CLAUDE_STATUSLINE_HOOK_OPTION)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|path| !path.is_empty())?;
        let shell = if cfg!(windows) {
            HookCommandShell::Windows
        } else {
            HookCommandShell::Posix
        };
        let command = build_guarded_hook_command(Path::new(hook), STATUSLINE_SUBCOMMAND, shell);
        let user = overlay
            .remove("statusLine")
            .or_else(|| effective_user_statusline(&statusline_sources(ctx)));
        Some(wrap_statusline(command, user))
    }
}

/// 低优先级在前。
fn statusline_sources(ctx: &CliAdapterContext) -> Vec<PathBuf> {
    let user_dir = ctx
        .login_account_dir()
        .or_else(|| crate::discovery::env_or_home("CLAUDE_CONFIG_DIR", ".claude"));
    let project = Path::new(ctx.launch_dir()).join(".claude");
    user_dir
        .map(|dir| dir.join("settings.json"))
        .into_iter()
        .chain([
            project.join("settings.json"),
            project.join("settings.local.json"),
        ])
        .collect()
}

fn effective_user_statusline(sources: &[PathBuf]) -> Option<Value> {
    sources.iter().rev().find_map(|path| {
        let content = std::fs::read(path).ok()?;
        let settings: Value = serde_json::from_slice(&content).ok()?;
        settings
            .get("statusLine")
            .filter(|v| v.is_object())
            .cloned()
    })
}

pub(super) fn wrap_statusline(command: String, user: Option<Value>) -> StatuslineInjection {
    let mut status_line = user
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let chain = status_line
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|cmd| !cmd.is_empty() && !cmd.contains(super::hooks::HOOK_BINARY_NAME))
        .map(str::to_string);
    status_line.insert("type".to_string(), Value::String("command".to_string()));
    status_line.insert("command".to_string(), Value::String(command));
    StatuslineInjection {
        status_line: Value::Object(status_line),
        chain,
    }
}

#[cfg(test)]
#[path = "statusline_tests.rs"]
mod tests;
