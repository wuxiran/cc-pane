//! 远程工作空间：Claude 在本机运行（本机的登录、供应商、启动档、MCP），文件与命令落在 SSH 机器上。
//!
//! 每个远端目录对应本机一个占位目录，里面的 [`MARKER_FILE`] 记着机器与远端路径。会话就是
//! 占位目录里的普通本机会话，所以换凭证、恢复、重启续接都走原有逻辑；适配器只在识别到标记时
//! 关掉碰本机文件 / 命令的内置工具，换成 `cc-panes-ctl remote-mcp` 提供的同类工具。

use std::path::Path;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

pub const MARKER_FILE: &str = ".ccpanes-remote.json";
/// `cc-panes-ctl` 的绝对路径，由启动链在识别到标记后写入 adapter options。
pub const CTL_OPTION: &str = "remoteWorkspaceCtl";
pub const MCP_SERVER_NAME: &str = "remote";

/// 会读写本机文件或在本机执行命令的内置工具。
const LOCAL_TOOLS: &str = "Bash,PowerShell,Monitor,Read,Edit,MultiEdit,Write,NotebookRead,\
NotebookEdit,Glob,Grep,LS,LSP,EnterWorktree,ExitWorktree";

/// 只读且限定在工作空间根目录内（见 `remote_workspace::tools`），不必逐次确认。
const READ_ONLY_TOOLS: &str = "mcp__remote__read,mcp__remote__list,mcp__remote__find,\
mcp__remote__search,mcp__remote__job";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkspaceMarker {
    pub machine_id: String,
    pub machine_name: String,
    pub path: String,
}

/// 目录不是占位目录返回 `None`。标记损坏必须报错：当成普通目录会让 Claude 拿着本机工具启动。
pub fn read_marker(dir: &Path) -> Result<Option<RemoteWorkspaceMarker>> {
    let file = dir.join(MARKER_FILE);
    let content = match std::fs::read_to_string(&file) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        // 路径里有一段不是目录，等同于没有标记
        Err(_) if !dir.is_dir() => return Ok(None),
        Err(error) => {
            return Err(error).with_context(|| format!("Failed to read {}", file.display()))
        }
    };
    let marker: RemoteWorkspaceMarker = serde_json::from_str(&content)
        .with_context(|| format!("Invalid remote workspace marker {}", file.display()))?;
    if marker.machine_id.trim().is_empty() || marker.path.trim().is_empty() {
        bail!("Incomplete remote workspace marker {}", file.display());
    }
    Ok(Some(marker))
}

/// 占位目录的项目设置：同样禁掉本机工具。启动参数由新版适配器加；升级后仍在跑的旧 daemon
/// 不认识标记，靠这份设置保证 Claude 不会拿着本机工具干活。
pub fn placeholder_settings() -> serde_json::Value {
    serde_json::json!({ "permissions": { "deny": LOCAL_TOOLS.split(',').collect::<Vec<_>>() } })
}

/// 换工具的启动参数。都写成 `--flag=value`：这两个参数可变长，分开写会吞掉后面的位置参数。
pub(crate) fn claude_tool_args() -> [String; 2] {
    [
        format!("--disallowedTools={LOCAL_TOOLS}"),
        format!("--allowedTools={READ_ONLY_TOOLS}"),
    ]
}

/// 远端工具的 stdio MCP 条目。
pub(crate) fn mcp_server_entry(ctl: &str, data_dir: &Path, project: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "stdio",
        "command": ctl,
        "args": ["--data-dir", data_dir.to_string_lossy(), "remote-mcp", "--workspace", project],
    })
}

#[cfg(test)]
#[path = "remote_workspace_tests.rs"]
mod tests;
