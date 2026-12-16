//! 进 WSL 会话的环境变量：代理变量剔除、脚本 `export` / `unset`、WSLENV 透传。

#[cfg(windows)]
use super::super::TerminalService;
#[cfg(windows)]
use crate::models::CliTool;
use std::collections::HashMap;
#[cfg(windows)]
use tracing::warn;

pub(in super::super) const WSL_PROXY_ENV_KEYS: [&str; 8] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

fn is_wsl_proxy_env_key(key: &str) -> bool {
    WSL_PROXY_ENV_KEYS
        .iter()
        .any(|candidate| key.eq_ignore_ascii_case(candidate))
}

pub(in super::super) fn strip_wsl_proxy_env_vars(env_vars: &mut HashMap<String, String>) {
    env_vars.retain(|key, _| !is_wsl_proxy_env_key(key));
}

#[cfg(windows)]
pub(super) fn push_wsl_env_exports(
    remote_parts: &mut Vec<String>,
    env_vars: &HashMap<String, String>,
) {
    let mut keys = env_vars.keys().collect::<Vec<_>>();
    keys.sort();
    for key in keys {
        if TerminalService::is_valid_env_key(key) {
            if let Some(value) = env_vars.get(key) {
                remote_parts.push(format!(
                    "export {}={}",
                    key,
                    TerminalService::shell_escape(value)
                ));
            }
        } else {
            warn!("Skipping WSL env var with invalid key: {}", key);
        }
    }
}

#[cfg(windows)]
pub(super) fn push_wsl_provider_env_unsets(
    remote_parts: &mut Vec<String>,
    cli_tool: CliTool,
    managed: bool,
) {
    push_wsl_provider_env_unsets_except(remote_parts, cli_tool, managed, &[]);
}

/// Remove inherited managed-provider settings while preserving values that were
/// forwarded directly through WSLENV for the current launch.
#[cfg(windows)]
pub(super) fn push_wsl_provider_env_unsets_except(
    remote_parts: &mut Vec<String>,
    cli_tool: CliTool,
    managed: bool,
    preserved_keys: &[String],
) {
    if !managed {
        return;
    }
    for key in crate::services::managed_provider_conflict_env_keys(cli_tool) {
        if !preserved_keys.iter().any(|preserved| preserved == key) {
            remote_parts.push(format!("unset {key}"));
        }
    }
}

#[cfg(windows)]
pub(super) fn remove_wsl_env_forwarding(env_vars: &mut HashMap<String, String>, keys: &[&str]) {
    let Some(existing) = env_vars.get("WSLENV") else {
        return;
    };
    let entries = existing
        .split(':')
        .filter(|entry| {
            !entry.is_empty() && !keys.iter().any(|key| entry.split('/').next() == Some(*key))
        })
        .map(str::to_string)
        .collect::<Vec<_>>();
    if entries.is_empty() {
        env_vars.remove("WSLENV");
    } else {
        env_vars.insert("WSLENV".to_string(), entries.join(":"));
    }
}

/// Add controlled Windows-to-WSL environment forwarding entries. Replacing an
/// existing entry for the same key prevents launch-provided WSLENV modifiers
/// from changing the credential value during conversion.
#[cfg(windows)]
pub(super) fn forward_wsl_env_vars(env_vars: &mut HashMap<String, String>, keys: &[String]) {
    if keys.is_empty() {
        return;
    }

    let mut entries = env_vars
        .get("WSLENV")
        .map(|value| {
            value
                .split(':')
                .filter(|entry| !entry.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    for key in keys {
        if !TerminalService::is_valid_env_key(key) {
            warn!("Skipping invalid WSLENV key: {}", key);
            continue;
        }
        entries.retain(|entry| entry.split('/').next() != Some(key.as_str()));
        entries.push(format!("{key}/u"));
    }

    env_vars.insert("WSLENV".to_string(), entries.join(":"));
}

#[cfg(windows)]
pub(super) fn push_wsl_ccpanes_env_exports(
    remote_parts: &mut Vec<String>,
    env_vars: &HashMap<String, String>,
) {
    let mut keys = env_vars
        .keys()
        .filter(|key| key.starts_with("CC_PANES_"))
        .collect::<Vec<_>>();
    keys.sort();
    for key in keys {
        if TerminalService::is_valid_env_key(key) {
            if let Some(value) = env_vars.get(key) {
                remote_parts.push(format!(
                    "export {}={}",
                    key,
                    TerminalService::shell_escape(value)
                ));
            }
        }
    }
}

/// Windows 进程环境到不了 guest bash。把 FORCE_COLOR / TERM 等写进远程脚本，
/// 否则 WSL 里的 Claude 仍按 hasColors()=false 画灰屏。
#[cfg(windows)]
pub(super) fn push_wsl_cli_color_env_exports(
    remote_parts: &mut Vec<String>,
    env_vars: &HashMap<String, String>,
) {
    remote_parts.push("unset NO_COLOR".to_string());
    remote_parts.push("unset NODE_DISABLE_COLORS".to_string());
    for key in crate::utils::CLI_COLOR_ENV_FORWARD_KEYS {
        if let Some(value) = env_vars.get(*key) {
            if TerminalService::is_valid_env_key(key) {
                remote_parts.push(format!(
                    "export {}={}",
                    key,
                    TerminalService::shell_escape(value)
                ));
            }
        }
    }
}

/// 并行度键（docs/107 P2）：WSLENV 已把宿主值透传进 guest，这里再按
/// `export K=${K:-v}` 兜一层——WSLENV 没带到、或登录 profile 清掉时补上，但
/// profile 自己设的值优先。只有五个非路径键；`RIPGREP_CONFIG_PATH` 是宿主路径，
/// 只走 WSLENV `/p` 翻译，不在脚本里写死。
#[cfg(windows)]
pub(super) fn push_wsl_perf_env_exports(
    remote_parts: &mut Vec<String>,
    env_vars: &HashMap<String, String>,
) {
    remote_parts.extend(crate::utils::perf_env::remote_export_statements(
        env_vars,
        TerminalService::shell_escape,
    ));
}
