//! Claude 在 WSL 里的工作空间 / 项目层与共享 MCP 条目（docs/110 批 4 补充），与本机
//! `ClaudeAdapter::generate_mcp_config` 同口径：
//! - 远程条目保留 `type`（http / sse）与 `headers`，回环地址换成 guest 能连到的 Windows 主机；
//! - stdio 条目是宿主命令，换成经 interop 起 `cc-panes-ctl.exe mcp-host-stdio`，在 Windows 侧跑
//!   （协议见 `host_stdio_mcp`）；做不到的跳过并 warn，日志只写名字与原因。
//!
//! 只给 Claude 用：Codex / OpenCode 仍只读 `WslWorkspaceInjection::mcp_http_servers`。
//! 纯数据变换，全平台编译并测试；写文件的调用点在 Windows-only 的 `write_wsl_claude_mcp_config`。
#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::{BTreeMap, HashMap};

use serde_json::{json, Map, Value};
use tracing::warn;

use super::super::ctl_sidecar::ctl_binary_path;
use super::wsl_codex::{rewrite_local_mcp_url_for_wsl, windows_path_to_wsl};
use super::TerminalService;
use crate::services::host_stdio_mcp::{HostStdioSpec, SPEC_ENV, SUBCOMMAND};

/// 不派生 Debug：请求头与 env 里有密钥。
#[derive(Clone, Default, PartialEq)]
pub(super) struct WslClaudeMcp {
    /// 工作空间 / 项目层条目（Claude 原生形状），已按启动档过滤。
    pub(super) workspace_servers: BTreeMap<String, Value>,
    /// 共享远程 MCP 与调用方附加 MCP 的传输方式、请求头；不在表里的是本机桥（无头 HTTP）。
    pub(super) shared_remote: BTreeMap<String, cc_cli_adapters::RemoteMcpSpec>,
    /// cc-panes-ctl.exe 的 guest 路径（`/mnt/c/...`）；None 时 stdio 条目进不去。
    pub(super) host_runner: Option<String>,
}

impl WslClaudeMcp {
    /// `mcpServers` 里除 ccpanes 以外的条目。同名时共享覆盖工作空间层（同本机）；
    /// `ccpanes` 是保留名，由调用方写入。
    pub(super) fn servers(
        &self,
        shared_mcp_urls: &HashMap<String, String>,
        windows_host: Option<&str>,
    ) -> Map<String, Value> {
        let reachable = |url: &str| match windows_host {
            Some(host) => rewrite_local_mcp_url_for_wsl(url, host),
            None => url.to_string(),
        };
        let mut servers = Map::new();
        for (name, config) in &self.workspace_servers {
            if name == "ccpanes" || shared_mcp_urls.contains_key(name) {
                continue;
            }
            match guest_entry(config, self.host_runner.as_deref(), &reachable) {
                Ok(entry) => {
                    servers.insert(name.clone(), entry);
                }
                Err(reason) => warn!(
                    server = %name,
                    reason,
                    "WSL Claude: skipping workspace/project MCP server"
                ),
            }
        }
        for (name, url) in shared_mcp_urls {
            if name == "ccpanes" {
                continue;
            }
            let mut entry = json!({ "type": "http", "url": reachable(url) });
            if let Some(remote) = self.shared_remote.get(name) {
                entry["type"] = json!(remote.transport);
                if !remote.headers.is_empty() {
                    entry["headers"] = json!(remote.headers);
                }
            }
            servers.insert(name.clone(), entry);
        }
        servers
    }
}

impl TerminalService {
    /// cc-panes-ctl.exe 的 guest 路径；描述没声明 `native_mcp_entries` 的 CLI 用不上。
    /// 不受 `CCPANES_MCP_PROXY` 约束，找不到时只丢 stdio 条目（`servers` 里 warn），不挡启动。
    pub(super) fn wsl_host_stdio_runner(
        &self,
        profile: &cc_cli_adapters::InjectionProfile,
    ) -> Option<String> {
        if !profile.runtimes.wsl.native_mcp_entries {
            return None;
        }
        let ctl = ctl_binary_path(self.effective_sidecar_resource_dir().as_deref())?;
        windows_path_to_wsl(&ctl)
    }
}

/// 一条本机条目 → guest 里可用的条目。其余字段（`headers`、`timeout` 等）原样保留。
fn guest_entry(
    config: &Value,
    host_runner: Option<&str>,
    reachable: &dyn Fn(&str) -> String,
) -> Result<Value, &'static str> {
    let mut entry = config.as_object().cloned().ok_or("not a JSON object")?;
    let has_command = entry
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| !command.trim().is_empty());
    if has_command {
        let runner = host_runner.ok_or("cc-panes-ctl.exe is not reachable from WSL")?;
        let spec = HostStdioSpec::from_entry(config).ok_or("malformed command, args or env")?;
        let encoded = spec.encode()?;
        entry.insert("type".to_string(), json!("stdio"));
        entry.insert("command".to_string(), json!(runner));
        entry.insert("args".to_string(), json!([SUBCOMMAND]));
        // `/w`：只在从 WSL 起 Windows 进程时传，值不做路径转换
        entry.insert(
            "env".to_string(),
            json!({ SPEC_ENV: encoded, "WSLENV": format!("{SPEC_ENV}/w") }),
        );
        return Ok(Value::Object(entry));
    }
    let url = entry
        .get("url")
        .and_then(Value::as_str)
        .map(reachable)
        .ok_or("neither a command nor a url")?;
    for key in ["command", "args", "env"] {
        entry.remove(key);
    }
    entry.insert("url".to_string(), json!(url));
    entry.entry("type").or_insert_with(|| json!("http"));
    Ok(Value::Object(entry))
}

#[cfg(test)]
#[path = "wsl_claude_mcp_tests.rs"]
mod tests;
