#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::HashMap;
use std::path::Path;

use anyhow::{anyhow, Result};

use super::wsl_codex::format_toml_value_for_cli;

const WSL_COMMAND_OPTION: &str = "mcpProxyWslCommand";

pub(super) fn invocation(
    adapter_options: &HashMap<String, serde_json::Value>,
    data_dir: &Path,
    launch_id: Option<&str>,
) -> Result<Option<cc_cli_adapters::McpProxyInvocation>> {
    let Some(invocation) =
        cc_cli_adapters::mcp_proxy_invocation_from_options(adapter_options, data_dir, launch_id)
    else {
        return Ok(None);
    };
    let wsl_command = adapter_options
        .get(WSL_COMMAND_OPTION)
        .and_then(serde_json::Value::as_str)
        .filter(|value| value.starts_with('/'))
        .ok_or_else(|| anyhow!("cc-panes-ctl WSL 代理缺少已探活的 cmd.exe 绝对路径"))?;
    wrap_windows_invocation(invocation, wsl_command).map(Some)
}

fn wrap_windows_invocation(
    invocation: cc_cli_adapters::McpProxyInvocation,
    wsl_command: &str,
) -> Result<cc_cli_adapters::McpProxyInvocation> {
    validate_cmd_arg(&invocation.command)?;
    for arg in &invocation.args {
        validate_cmd_arg(arg)?;
    }

    // 参数分别交给 WSL interop 做 Windows argv 引用；call 能正确执行带空格的绝对路径。
    // 不经过 start，stdio 与终止信号继续落到唯一的直接子进程。
    let mut args = vec!["/D".to_string(), "/C".to_string(), "call".to_string()];
    args.push(invocation.command);
    args.extend(invocation.args);
    Ok(cc_cli_adapters::McpProxyInvocation {
        command: wsl_command.to_string(),
        args,
    })
}

fn validate_cmd_arg(value: &str) -> Result<()> {
    let has_unquoted_parenthesis =
        !value.chars().any(char::is_whitespace) && value.contains(['(', ')']);
    if value.contains(['\0', '\r', '\n', '"', '%', '!', '&', '|', '<', '>', '^'])
        || has_unquoted_parenthesis
    {
        return Err(anyhow!(
            "cc-panes-ctl WSL 代理参数含 cmd.exe 无法安全传递的字符"
        ));
    }
    Ok(())
}

pub(super) fn push_codex_overrides(
    args: &mut Vec<String>,
    invocation: &cc_cli_adapters::McpProxyInvocation,
) {
    args.push("-c".to_string());
    args.push(format!(
        "mcp_servers.ccpanes.command={}",
        format_toml_value_for_cli(&toml::Value::String(invocation.command.clone()))
    ));
    args.push("-c".to_string());
    args.push(format!(
        "mcp_servers.ccpanes.args={}",
        format_toml_value_for_cli(&toml::Value::Array(
            invocation
                .args
                .iter()
                .cloned()
                .map(toml::Value::String)
                .collect()
        ))
    ));
    args.push("-c".to_string());
    args.push("mcp_servers.ccpanes.enabled=true".to_string());
    args.push("-c".to_string());
    args.push(cc_cli_adapters::ccpanes_enabled_tools_override());
}

#[cfg(windows)]
pub(super) fn configure_interop_command(
    adapter_options: &mut HashMap<String, serde_json::Value>,
    wsl_path: &Path,
    distro: &str,
) -> Result<()> {
    let script = r#"cmd_path=$(command -v cmd.exe) || exit 20
timeout 3 "$cmd_path" /D /C exit /B 0 >/dev/null 2>&1 || exit 21
printf '%s' "$cmd_path""#;
    let args = vec![
        "-d".to_string(),
        distro.to_string(),
        "--".to_string(),
        "bash".to_string(),
        "--noprofile".to_string(),
        "--norc".to_string(),
        "-c".to_string(),
        script.to_string(),
    ];
    let command =
        cc_cli_adapters::run_with_timeout(wsl_path, &args, std::time::Duration::from_secs(5))
            .map(|value| value.trim().to_string())
            .filter(|value| value.starts_with('/') && !value.contains(['\r', '\n']))
            .ok_or_else(|| interop_error(distro))?;
    adapter_options.insert(WSL_COMMAND_OPTION.to_string(), serde_json::json!(command));
    Ok(())
}

#[cfg(not(windows))]
pub(super) fn configure_interop_command(
    _adapter_options: &mut HashMap<String, serde_json::Value>,
    _wsl_path: &Path,
    _distro: &str,
) -> Result<()> {
    Err(anyhow!("WSL launch is only supported on Windows"))
}

fn interop_error(distro: &str) -> anyhow::Error {
    anyhow!(
        "WSL 发行版 {distro} 无法执行 cmd.exe：Windows interop 或 Windows PATH 注入可能已禁用；请在 /etc/wsl.conf 启用 [interop] enabled=true 与 appendWindowsPath=true，执行 wsl --shutdown 后重试，或关闭 CCPANES_MCP_PROXY"
    )
}

#[cfg(test)]
#[path = "wsl_mcp_proxy_tests.rs"]
mod tests;
