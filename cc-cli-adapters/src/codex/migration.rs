//! 一次性迁移：残留的全局 ccpanes MCP 段、旧隔离目录的会话历史

use super::CodexAdapter;
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item};
#[cfg(any(windows, not(test)))]
use tracing::info;

impl CodexAdapter {
    // 同 atomic_file::replace_file：cfg(test) 下的 return 是结构性的，去掉会让
    // cfg(not(test)) 那段在测试构建里被执行。
    #[allow(clippy::needless_return)]
    pub(super) fn migrate_stale_global_ccpanes_mcp_config(data_dir: &Path) {
        #[cfg(test)]
        {
            let _ = data_dir;
            return;
        }

        #[cfg(not(test))]
        {
            let Some(home) = Self::real_codex_home() else {
                return;
            };
            let path = home.join("config.toml");
            match Self::migrate_stale_global_ccpanes_mcp_config_at(&path, Some(data_dir)) {
                Ok(true) => info!(
                    config = %path.display(),
                    "codex: removed stale global ccpanes MCP config"
                ),
                Ok(false) => {}
                Err(error) => tracing::warn!(
                    config = %path.display(),
                    error = %error,
                    "codex: failed to migrate stale global ccpanes MCP config"
                ),
            }
        }
    }

    fn migrate_stale_global_ccpanes_mcp_config_at(
        path: &Path,
        data_dir: Option<&Path>,
    ) -> Result<bool> {
        if !path.exists() {
            return Ok(false);
        }

        let content = fs::read_to_string(path)
            .with_context(|| format!("failed to read Codex config {}", path.display()))?;
        let mut document = content
            .parse::<DocumentMut>()
            .with_context(|| format!("failed to parse Codex config {}", path.display()))?;

        let should_remove = document
            .get("mcp_servers")
            .and_then(|servers| servers.get("ccpanes"))
            .map(Self::is_stale_global_ccpanes_mcp_config)
            .unwrap_or(false);

        if !should_remove {
            return Ok(false);
        }

        let backup_path = Self::sibling_path_with_suffix(path, ".bak");
        crate::config_backup::back_up_once(path, &backup_path, data_dir)?;

        if let Some(servers) = document
            .get_mut("mcp_servers")
            .and_then(Item::as_table_like_mut)
        {
            servers.remove("ccpanes");
        }

        Self::write_file_via_temp_rename(path, &document.to_string())?;
        Ok(true)
    }

    /// WSL 版 stale ccpanes 迁移：清掉 **WSL 内** `~/.codex/config.toml`（或 `$CODEX_HOME`）里
    /// 残留的旧 CC-Panes ccpanes 段——WSL codex 读的是 Linux 侧这份配置，本地迁移够不到它。
    /// 复用与本地完全相同的签名匹配 + 备份 + 原子写，只是文件经 `wsl.exe wslpath -w` 定位为
    /// Windows UNC 路径。best-effort，失败不阻断启动。
    #[cfg(windows)]
    pub fn migrate_stale_wsl_ccpanes_mcp_config(wsl_path: &Path, distro: &str) {
        // 每进程每 distro 只跑一次：这是一次性迁移，每次 create_session 都冷跑一次
        // wsl.exe（wslpath）+ UNC IO 会把 daemon 客户端的 read 超时吃穿。
        // 成功失败都记为已跑——best-effort，daemon/app 重启自然重试。
        if Self::wsl_migration_already_attempted(distro) {
            return;
        }
        let Some(win_path) = Self::resolve_wsl_codex_config_windows_path(wsl_path, distro) else {
            return;
        };
        match Self::migrate_stale_global_ccpanes_mcp_config_at(&win_path, None) {
            Ok(true) => info!(
                config = %win_path.display(),
                distro,
                "codex(wsl): removed stale global ccpanes MCP config"
            ),
            Ok(false) => {}
            Err(error) => tracing::warn!(
                config = %win_path.display(),
                distro,
                error = %error,
                "codex(wsl): failed to migrate stale global ccpanes MCP config"
            ),
        }
    }

    #[cfg(not(windows))]
    pub fn migrate_stale_wsl_ccpanes_mcp_config(_wsl_path: &Path, _distro: &str) {}

    /// check-and-insert：返回该 distro 是否已尝试过迁移（首次调用返回 false 并登记）。
    #[cfg(windows)]
    fn wsl_migration_already_attempted(distro: &str) -> bool {
        use std::collections::HashSet;
        use std::sync::{Mutex, OnceLock};
        static ATTEMPTED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
        let attempted = ATTEMPTED.get_or_init(|| Mutex::new(HashSet::new()));
        match attempted.lock() {
            Ok(mut set) => !set.insert(distro.to_string()),
            // 锁中毒时宁可重跑迁移也不跳过
            Err(_) => false,
        }
    }

    /// 在 WSL 内解析 codex config 路径（`$CODEX_HOME/config.toml`，否则 `$HOME/.codex/config.toml`），
    /// 存在则 `wslpath -w` 转成 Windows 可访问路径（UNC）。文件不存在 / 解析失败 → None。
    #[cfg(windows)]
    fn resolve_wsl_codex_config_windows_path(wsl_path: &Path, distro: &str) -> Option<PathBuf> {
        let script = r#"cfg="${CODEX_HOME:-$HOME/.codex}/config.toml"; [ -f "$cfg" ] || exit 0; wslpath -w "$cfg""#;
        let output = crate::run_wsl_script_via_stdin(wsl_path, distro, script, &[])?;
        let win = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if win.is_empty() {
            None
        } else {
            Some(PathBuf::from(win))
        }
    }

    pub(super) fn is_stale_global_ccpanes_mcp_config(server: &Item) -> bool {
        let old_url_signature = server
            .get("url")
            .and_then(Item::as_str)
            .map(Self::is_old_ccpanes_mcp_url)
            .unwrap_or(false);
        let old_bearer_env =
            server.get("bearer_token_env_var").and_then(Item::as_str) == Some("CC_PANES_API_TOKEN");
        old_url_signature || old_bearer_env
    }

    fn is_old_ccpanes_mcp_url(url: &str) -> bool {
        let Some(after_scheme) = url
            .strip_prefix("http://")
            .or_else(|| url.strip_prefix("https://"))
        else {
            return false;
        };

        let authority_end = after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len());
        let authority = after_scheme[..authority_end]
            .rsplit('@')
            .next()
            .unwrap_or_default();
        let host = if let Some(rest) = authority.strip_prefix('[') {
            rest.split(']').next().unwrap_or_default()
        } else {
            authority.split(':').next().unwrap_or_default()
        };
        let host = host.to_ascii_lowercase();
        let is_loopback = host == "localhost" || host == "127.0.0.1" || host == "::1";
        if !is_loopback {
            return false;
        }

        let path_and_after = &after_scheme[authority_end..];
        let path = path_and_after.split(['?', '#']).next().unwrap_or_default();
        if !path.starts_with("/mcp") {
            return false;
        }

        let query = path_and_after
            .split_once('?')
            .map(|(_, query)| query.split('#').next().unwrap_or_default())
            .unwrap_or_default();
        query
            .split('&')
            .filter(|part| !part.is_empty())
            .any(|part| part.split('=').next() == Some("token"))
    }

    /// 旧隔离目录根：历史上 CC-Panes 把 Codex 关进 `~/.cache/cc-panes/codex-home/{sessionId}`，
    /// 现已去隔离（直用真实 ~/.codex），此根仅用于一次性迁移旧会话历史。
    fn legacy_isolated_home_root() -> Option<PathBuf> {
        dirs::home_dir().map(|home| home.join(".cache").join("cc-panes").join("codex-home"))
    }

    /// 一次性把旧隔离目录里的会话历史救回真实 ~/.codex/sessions，让旧对话能 resume。
    ///
    /// 旧隔离目录结构为 `<root>/<sessionId>/sessions/YYYY/MM/DD/rollout-*.jsonl`。
    /// 按原相对路径补齐到真实 home 的 sessions 下（目标已存在则跳过，绝不覆盖）。
    /// best-effort：任何步骤失败都不阻断启动；用 marker 文件避免每次启动重扫。
    pub(super) fn migrate_legacy_isolated_sessions() {
        let Some(root) = Self::legacy_isolated_home_root() else {
            return;
        };
        let marker = root.parent().map(|p| p.join(".codex-home-migrated"));
        if let Some(ref m) = marker {
            if m.exists() {
                return;
            }
        }
        let Some(real_home) = Self::real_codex_home() else {
            return;
        };
        let real_sessions = real_home.join("sessions");

        let Ok(entries) = fs::read_dir(&root) else {
            // 根不存在（从未隔离过）也算"已迁移"，写 marker 避免反复 read_dir。
            if let Some(ref m) = marker {
                let _ = fs::write(m, "");
            }
            return;
        };

        for entry in entries.flatten() {
            let src_sessions = entry.path().join("sessions");
            if !src_sessions.is_dir() {
                continue;
            }
            Self::copy_sessions_tree(&src_sessions, &real_sessions);
        }

        if let Some(ref m) = marker {
            let _ = fs::write(m, "");
        }
    }

    /// 递归拷贝 sessions 子树，目标已存在的文件跳过（不覆盖真实历史）。best-effort。
    fn copy_sessions_tree(src: &Path, dst: &Path) {
        let Ok(entries) = fs::read_dir(src) else {
            return;
        };
        if fs::create_dir_all(dst).is_err() {
            return;
        }
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let child_src = entry.path();
            let child_dst = dst.join(entry.file_name());
            if file_type.is_dir() {
                Self::copy_sessions_tree(&child_src, &child_dst);
            } else if file_type.is_file() && !child_dst.exists() {
                let _ = fs::copy(&child_src, &child_dst);
            }
        }
    }
}

#[cfg(test)]
#[path = "migration_tests.rs"]
mod tests;
