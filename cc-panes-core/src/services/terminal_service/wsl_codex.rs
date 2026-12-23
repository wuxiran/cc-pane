#![cfg_attr(not(windows), allow(dead_code))]
//! 在 WSL 里启动会话：解析目标发行版、准备环境 / MCP / skill，并拼出启动命令。

mod cli_command;
mod codex_command;
mod env;
mod host_probe;
mod launch_script;
mod launch_target;
mod mcp_config;
mod native_cli;
mod paths;
mod pi_state;
mod scope;
mod skill_sync;
mod toml_format;
mod workspace_injection;

pub(super) use env::{strip_wsl_proxy_env_vars, WSL_PROXY_ENV_KEYS};
pub(super) use mcp_config::{cleanup_session_mcp_configs, rewrite_local_mcp_url_for_wsl};
pub(crate) use native_cli::{detect_native_cli_missing, native_cli_install_hint};
pub(super) use paths::windows_path_to_wsl;
pub(super) use pi_state::WslManagedPiStateCleanup;
pub(super) use toml_format::format_toml_value_for_cli;
pub(super) use workspace_injection::WslWorkspaceInjection;

#[cfg(test)]
#[path = "wsl_codex_tests.rs"]
mod tests;
