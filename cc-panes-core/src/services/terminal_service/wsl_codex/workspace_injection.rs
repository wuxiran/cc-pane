//! 工作空间层进 WSL 会话的部分：HTTP MCP 与 skill 目录（docs/98）。

use super::paths::windows_path_to_wsl;
use std::path::{Path, PathBuf};

/// 工作空间层里能进 WSL 会话的那部分（docs/98）：
/// - `mcp_http_servers`：工作空间 / 项目 `mcp.json` 里的 **HTTP** 型条目（name → url），
///   stdio 条目是宿主命令，进不了 guest，已在上游过滤掉；启动档的 allowed 过滤也已应用。
/// - `claude_plugin_dirs`：内置 + 工作空间 skill 根目录的 `/mnt/...` 路径，Claude 走 `--plugin-dir`。
/// - `codex_workspace_skills`：工作空间下每个 skill 目录 → `(WSL 内链接名, /mnt 目标)`，
///   Codex 在 `$CODEX_HOME/skills` 下建符号链接（内置 skill 仍走既有的拷贝同步）。
#[derive(Debug, Clone, Default, PartialEq)]
pub(in super::super) struct WslWorkspaceInjection {
    pub mcp_http_servers: Vec<(String, String)>,
    pub claude_plugin_dirs: Vec<String>,
    pub codex_workspace_skills: Vec<(String, String)>,
    /// 用来清理本工作空间旧链接的前缀（`ccpanes-ws-<slug>-`）
    pub codex_workspace_link_prefix: Option<String>,
    /// 启动档要求「只用选中的 MCP」（docs/110 批 3/4）：Claude 在 WSL 里同样加 `--strict-mcp-config`。
    pub isolate_mcp: bool,
}

impl WslWorkspaceInjection {
    pub(in super::super) fn build(
        workspace_mcp_servers: &std::collections::BTreeMap<String, serde_json::Value>,
        allowed_mcp_server_ids: &[String],
        disable_unlisted_mcp_servers: bool,
        host_skill_mount_paths: &[String],
        workspace_skill_root: Option<&Path>,
        workspace_name: Option<&str>,
    ) -> Self {
        let mcp_http_servers = workspace_mcp_servers
            .iter()
            .filter(|(name, _)| {
                !disable_unlisted_mcp_servers || allowed_mcp_server_ids.iter().any(|id| id == *name)
            })
            .filter_map(|(name, config)| {
                config
                    .get("url")
                    .and_then(|url| url.as_str())
                    .map(|url| (name.clone(), url.to_string()))
            })
            .collect();
        let claude_plugin_dirs: Vec<String> = host_skill_mount_paths
            .iter()
            .filter_map(|path| windows_path_to_wsl(Path::new(path)))
            .collect();

        // 工作空间根没在挂载列表里（启动档关了、目录为空）就不建链接
        let workspace_mounted = workspace_skill_root
            .map(|root| {
                host_skill_mount_paths
                    .iter()
                    .any(|path| Path::new(path) == root)
            })
            .unwrap_or(false);
        let slug = workspace_name.map(codex_workspace_slug);
        let codex_workspace_link_prefix = slug.as_ref().map(|slug| format!("ccpanes-ws-{slug}-"));
        let codex_workspace_skills = match (
            workspace_mounted,
            workspace_skill_root,
            &codex_workspace_link_prefix,
        ) {
            (true, Some(root), Some(prefix)) => list_workspace_skill_dirs(root)
                .into_iter()
                .filter_map(|dir| {
                    let target = windows_path_to_wsl(&dir)?;
                    let name = dir.file_name()?.to_str()?.to_string();
                    Some((format!("{prefix}{name}"), target))
                })
                .collect(),
            _ => Vec::new(),
        };
        Self {
            mcp_http_servers,
            claude_plugin_dirs,
            codex_workspace_skills,
            codex_workspace_link_prefix,
            isolate_mcp: disable_unlisted_mcp_servers,
        }
    }
}

fn fnv1a32(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c9dc5;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x01000193);
    }
    hash
}

/// 工作空间名 → 只含 `[a-z0-9-]` 的短 slug，做 Codex 链接名前缀。
pub(super) fn codex_workspace_slug(name: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in name.chars() {
        let mapped = if ch.is_ascii_alphanumeric() {
            Some(ch.to_ascii_lowercase())
        } else if ch == '-' || ch == '_' || ch.is_whitespace() {
            Some('-')
        } else {
            None
        };
        match mapped {
            Some('-') if last_dash || slug.is_empty() => {}
            Some(c) => {
                last_dash = c == '-';
                slug.push(c);
            }
            None => {}
        }
    }
    let slug = slug.trim_end_matches('-').to_string();
    if slug.is_empty() {
        // Non-ASCII names (e.g. 化工平台) would otherwise all become "workspace"
        // and share one Codex skill-link prefix.
        format!("u{hash:08x}", hash = fnv1a32(name.as_bytes()))
    } else {
        slug
    }
}

/// `<root>/skills/<dir>/SKILL.md` 或 `<root>/<dir>/SKILL.md` 两种布局都认。
fn list_workspace_skill_dirs(root: &Path) -> Vec<PathBuf> {
    let candidates = [root.join("skills"), root.to_path_buf()];
    let mut dirs = Vec::new();
    for base in candidates {
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join("SKILL.md").is_file() {
                dirs.push(path);
            }
        }
        if !dirs.is_empty() {
            break;
        }
    }
    dirs.sort();
    dirs
}
