//! 远程工作空间（docs/126）：Claude 在本机跑，文件与命令在 SSH 机器上。
//!
//! - [`prepare`]：连上机器确认目录存在，建 / 刷新本机占位目录（标记 + `CLAUDE.md`）；
//! - [`shell`]：SSH 上的命令执行、SFTP 与连接复用；
//! - [`tools`]：`cc-panes-ctl remote-mcp` 暴露给 Claude 的工具。

pub mod paths;
pub mod rpc;
pub mod shell;
pub mod tools;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use cc_cli_adapters::remote_workspace::{
    placeholder_settings, read_marker, RemoteWorkspaceMarker, MARKER_FILE,
};
use sha2::{Digest, Sha256};

use self::paths::RemoteRoot;
use self::shell::RemoteShell;
use self::tools::RemoteTools;
use crate::models::SshMachine;
use crate::services::{SshConnectionService, SshCredentialService, SshMachineService};
use crate::utils::atomic_file::write_atomic;
use crate::utils::error::AppError;

const MAX_INSTRUCTIONS: usize = 64 * 1024;

/// 本机占位目录：同一台机器的同一个目录总是同一个，会话历史才能续上。目录名带机器名，标签和
/// 历史里一眼能看出在哪台电脑；机器之后改名仍沿用已有目录。
pub fn local_dir(data_dir: &Path, machine_id: &str, machine: &str, root: &RemoteRoot) -> PathBuf {
    let digest = Sha256::digest(format!("{machine_id}\n{}", root.identity()).as_bytes());
    let hash: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    let parent = data_dir.join("remote-workspaces").join(hash);
    let existing = std::fs::read_dir(&parent)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.join(MARKER_FILE).is_file());
    existing.unwrap_or_else(|| parent.join(format!("{}@{}", safe(root.name()), safe(machine))))
}

fn safe(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '-'
            }
        })
        .take(40)
        .collect();
    name.trim_matches(['.', '-']).to_string()
}

/// 连接机器、确认远端目录，返回可以直接当项目路径启动的本机占位目录。阻塞。
pub fn prepare(
    data_dir: &Path,
    connection: Arc<SshConnectionService>,
    machine: &SshMachine,
    path: &str,
) -> Result<PathBuf> {
    // 远端工具在独立进程里连接，只读得到系统钥匙串；密码只在本进程内存里时会话打得开、工具却全部
    // 失败，所以在这里就说清楚。
    if let Some(name) = connection.machine_without_saved_password(machine) {
        return Err(AppError::coded_with_params(
            "REMOTE_WORKSPACE_PASSWORD_NOT_SAVED",
            format!("The SSH password of {name} is not saved on this computer. Edit the SSH host, select \"Remember password\", then try again."),
            HashMap::from([("name".to_string(), name)]),
        )
        .into());
    }
    let shell = RemoteShell::new(connection, machine.clone());
    let root = shell.resolve_root(path)?;
    if !shell.is_dir(root.as_str())? {
        bail!("{} is not a directory on {}", root.as_str(), machine.name);
    }
    let instructions = shell
        .read_bytes(&root.resolve("CLAUDE.md")?, MAX_INSTRUCTIONS as u64)
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let dir = local_dir(data_dir, &machine.id, &machine.name, &root);
    std::fs::create_dir_all(&dir).with_context(|| format!("Failed to create {}", dir.display()))?;
    write_atomic(
        &dir.join("CLAUDE.md"),
        instructions_text(&machine.name, &root, instructions.as_deref()).as_bytes(),
    )?;
    std::fs::create_dir_all(dir.join(".claude"))?;
    write_atomic(
        &dir.join(".claude").join("settings.json"),
        serde_json::to_string_pretty(&placeholder_settings())?.as_bytes(),
    )?;
    let marker = RemoteWorkspaceMarker {
        machine_id: machine.id.clone(),
        machine_name: machine.name.clone(),
        path: root.as_str().to_string(),
    };
    write_atomic(
        &dir.join(MARKER_FILE),
        serde_json::to_string_pretty(&marker)?.as_bytes(),
    )?;
    Ok(dir)
}

/// 占位目录只能由支持它的 CLI 在本机启动。别的 CLI 会在这个空目录里拿着本机工具干活，WSL 启动
/// 不经过适配器、同样换不上远端工具。纯 shell 不受限。
pub fn check_launch(
    dir: &Path,
    cli_name: &str,
    supported: bool,
    runtime_kind: &str,
) -> Result<bool> {
    let Some(marker) = read_marker(dir)? else {
        return Ok(false);
    };
    if supported && runtime_kind == "local" {
        return Ok(true);
    }
    Err(AppError::coded_with_params(
        "REMOTE_WORKSPACE_LAUNCH_UNSUPPORTED",
        format!(
            "This folder stands for a project on {}. Only Claude Code running directly on this computer (not in WSL) can open it; {cli_name} ({runtime_kind}) cannot.",
            marker.machine_name
        ),
        HashMap::from([
            ("name".to_string(), marker.machine_name),
            ("cli".to_string(), cli_name.to_string()),
        ]),
    )
    .into())
}

/// 按占位目录里的标记打开远端工具。不连网：第一次调用工具时才连接。
pub fn open(data_dir: &Path, workspace: &Path) -> Result<RemoteTools> {
    let marker = read_marker(workspace)?
        .with_context(|| format!("{} is not a remote workspace", workspace.display()))?;
    let credentials = Arc::new(SshCredentialService::default());
    let connection = Arc::new(SshConnectionService::new(
        credentials.clone(),
        data_dir.join("ssh-known-hosts"),
    ));
    let machine = SshMachineService::with_connection_service(
        data_dir.join("ssh-machines.json"),
        credentials,
        connection.clone(),
    )
    .get(&marker.machine_id)
    .with_context(|| {
        format!(
            "SSH machine {} was removed from CC-Panes",
            marker.machine_name
        )
    })?;
    Ok(RemoteTools::new(
        RemoteShell::new(connection, machine),
        RemoteRoot::new(&marker.path)?,
    ))
}

fn instructions_text(machine: &str, root: &RemoteRoot, project: Option<&str>) -> String {
    let shell = if root.is_windows() {
        "PowerShell"
    } else {
        "the login shell"
    };
    let mut text = format!(
        "<!-- Generated by CC-Panes on every launch; edit the remote CLAUDE.md instead. -->\n\
# Remote workspace\n\n\
You run on the user's own computer, but this project lives on another machine.\n\n\
- Machine: {machine} ({})\n- Project root: `{}`\n\n\
Use the `remote` MCP tools (`read`, `list`, `find`, `search`, `write`, `edit`, `run`, `job`, `stop_job`) for \
all project files and commands. `run` executes in {shell} on that machine, starting in the project \
root. Start anything that may take more than two minutes with `background: true` and follow it with \
`job`. The local working directory is only a placeholder: do not look for project files there. \
Other MCP servers and skills still act on the user's own computer.\n",
        if root.is_windows() { "Windows" } else { "Unix" },
        root.as_str(),
    );
    if let Some(project) = project.map(str::trim).filter(|text| !text.is_empty()) {
        text.push_str("\n# Project instructions (remote CLAUDE.md)\n\n");
        text.push_str(project);
        text.push('\n');
    }
    text
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
