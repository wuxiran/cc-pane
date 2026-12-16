//! YOLO 启动的项目信任预写与卸载清理（`config.toml` 的 `projects`）

use super::CodexAdapter;
use crate::CliAdapterContext;
use anyhow::{anyhow, Context, Result};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item};
use tracing::info;

/// YOLO trust 条目的归属标记（行内注释）。改动它会让既有标记失联——
/// cleanup 按 contains 匹配，只能追加变体、不能改写。
const CCPANES_TRUST_MARKER: &str = "managed by cc-panes";

impl CodexAdapter {
    pub(super) fn prewrite_trusted_projects_at(
        path: &Path,
        trust_keys: &[String],
        yolo_mode: bool,
        data_dir: Option<&Path>,
    ) -> Result<bool> {
        if !yolo_mode {
            return Ok(false);
        }

        let trust_keys = trust_keys
            .iter()
            .map(String::as_str)
            .filter(|key| !key.is_empty())
            .collect::<BTreeSet<_>>();
        if trust_keys.is_empty() {
            return Ok(false);
        }

        use std::sync::{Mutex, OnceLock};
        static TRUST_CONFIG_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let _guard = TRUST_CONFIG_WRITE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .map_err(|_| anyhow!("Codex trust config write lock is poisoned"))?;

        let content = if path.is_file() {
            fs::read_to_string(path)
                .with_context(|| format!("failed to read Codex config {}", path.display()))?
        } else {
            String::new()
        };
        let mut document = if content.trim().is_empty() {
            DocumentMut::new()
        } else {
            content
                .parse::<DocumentMut>()
                .with_context(|| format!("failed to parse Codex config {}", path.display()))?
        };
        if !Self::merge_trusted_projects(&mut document, path, &trust_keys)? {
            return Ok(false);
        }
        // 首次改动前留底：trust 是持久改变用户安全边界的写入，对齐
        // stale MCP 迁移路径的备份纪律（.bak 已存在则不覆盖——保留最早状态）
        if !content.trim().is_empty() {
            let backup_path = Self::sibling_path_with_suffix(path, ".bak");
            crate::config_backup::back_up_once(path, &backup_path, data_dir)?;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!(
                    "failed to create Codex config directory {}",
                    parent.display()
                )
            })?;
        }
        Self::write_file_via_temp_rename(path, &document.to_string())?;
        Ok(true)
    }

    fn merge_trusted_projects(
        document: &mut DocumentMut,
        path: &Path,
        trust_keys: &BTreeSet<&str>,
    ) -> Result<bool> {
        let projects_item = document.entry("projects").or_insert_with(|| {
            let mut table = toml_edit::Table::new();
            table.set_implicit(true);
            Item::Table(table)
        });
        let projects_are_inline = projects_item.is_inline_table();
        let projects = projects_item.as_table_like_mut().ok_or_else(|| {
            anyhow!(
                "Codex config {} has a non-table projects entry",
                path.display()
            )
        })?;

        let mut changed = false;
        for trust_key in trust_keys {
            if let Some(project) = projects.get_mut(trust_key) {
                let project_is_inline = project.is_inline_table();
                let project = project.as_table_like_mut().ok_or_else(|| {
                    anyhow!(
                        "Codex config {} has a non-table project entry for {trust_key}",
                        path.display()
                    )
                })?;
                // An existing value, including explicit `untrusted`, is a user decision.
                if !project.contains_key("trust_level") {
                    project.insert("trust_level", Self::trusted_value(project_is_inline));
                    changed = true;
                }
                continue;
            }

            let project = Self::new_trusted_project_item(projects_are_inline);
            projects.insert(trust_key, project);
            changed = true;
        }
        Ok(changed)
    }

    /// CC-Panes 写入的 trust 值带行内注释标记，供 `cleanup_user_injections`
    /// 识别归属——这是唯一持久改变用户 codex 安全边界的写入，必须可回收。
    /// inline table 内不允许注释（TOML 语法），inline 形态下不打标记，
    /// 清理时保守跳过。
    fn trusted_value(inline: bool) -> Item {
        let mut value = toml_edit::Value::from("trusted");
        if !inline {
            value
                .decor_mut()
                .set_suffix(format!(" # {CCPANES_TRUST_MARKER}"));
        }
        Item::Value(value)
    }

    fn new_trusted_project_item(inline: bool) -> Item {
        if inline {
            let mut table = toml_edit::InlineTable::new();
            table.insert("trust_level", toml_edit::Value::from("trusted"));
            Item::Value(toml_edit::Value::InlineTable(table))
        } else {
            let mut table = toml_edit::Table::new();
            table.insert("trust_level", Self::trusted_value(false));
            Item::Table(table)
        }
    }

    /// trust_level 值是否带 CC-Panes 归属标记（行内注释）。
    pub(super) fn is_ccpanes_marked_item(item: &Item) -> bool {
        item.as_value()
            .map(|value| value.decor().suffix())
            .and_then(|suffix| suffix.and_then(|raw| raw.as_str()))
            .map(|suffix| suffix.contains(CCPANES_TRUST_MARKER))
            .unwrap_or(false)
    }

    /// 卸载清理：移除带标记的 trust 条目 + 签名匹配的 ccpanes MCP 段。
    /// 只认自己的标记/签名，用户手写的 trust 与同名段一律不碰。
    pub(super) fn remove_ccpanes_injections_at(path: &Path) -> Result<bool> {
        if !path.is_file() {
            return Ok(false);
        }
        let content = fs::read_to_string(path)
            .with_context(|| format!("failed to read Codex config {}", path.display()))?;
        let mut document = content
            .parse::<DocumentMut>()
            .with_context(|| format!("failed to parse Codex config {}", path.display()))?;

        let mut changed = false;
        if let Some(projects) = document
            .get_mut("projects")
            .and_then(Item::as_table_like_mut)
        {
            let keys = projects
                .iter()
                .map(|(key, _)| key.to_string())
                .collect::<Vec<_>>();
            for key in keys {
                let Some(project) = projects.get_mut(&key).and_then(Item::as_table_like_mut) else {
                    continue;
                };
                let marked = project
                    .get("trust_level")
                    .map(Self::is_ccpanes_marked_item)
                    .unwrap_or(false);
                if !marked {
                    continue;
                }
                project.remove("trust_level");
                changed = true;
                if project.is_empty() {
                    projects.remove(&key);
                }
            }
        }

        let stale_mcp = document
            .get("mcp_servers")
            .and_then(|servers| servers.get("ccpanes"))
            .map(Self::is_stale_global_ccpanes_mcp_config)
            .unwrap_or(false);
        if stale_mcp {
            if let Some(servers) = document
                .get_mut("mcp_servers")
                .and_then(Item::as_table_like_mut)
            {
                servers.remove("ccpanes");
                changed = true;
            }
        }

        if !changed {
            return Ok(false);
        }
        Self::write_file_via_temp_rename(path, &document.to_string())?;
        Ok(true)
    }

    fn host_project_trust_key(project_path: &str) -> String {
        if cfg!(windows) {
            project_path.to_ascii_lowercase()
        } else {
            project_path.to_string()
        }
    }

    pub(super) fn ensure_yolo_local_project_trust(ctx: &CliAdapterContext) {
        if !ctx.yolo_mode {
            return;
        }
        let Some(home) = Self::codex_home(ctx) else {
            tracing::warn!("codex: unable to resolve CODEX_HOME for project trust prewrite");
            return;
        };
        let project_path = ctx
            .workspace_path
            .as_deref()
            .unwrap_or(ctx.project_path.as_str());
        let trust_keys = vec![Self::host_project_trust_key(project_path)];
        // 登录账号目录里的 config.toml 是指向默认目录的链接：写原件，否则「临时文件 +
        // rename」会把链接换成一份私有副本，设置从此不再共享。
        let config_path = crate::resolve_link_target(&home.join("config.toml"));
        match Self::prewrite_trusted_projects_at(
            &config_path,
            &trust_keys,
            true,
            Some(&ctx.data_dir),
        ) {
            Ok(true) => info!(
                config = %config_path.display(),
                project_path,
                "codex: trusted YOLO launch directory"
            ),
            Ok(false) => {}
            Err(error) => tracing::warn!(
                config = %config_path.display(),
                project_path,
                error = %error,
                "codex: failed to prewrite YOLO project trust; continuing launch"
            ),
        }
    }

    pub(super) fn sibling_path_with_suffix(path: &Path, suffix: &str) -> PathBuf {
        let mut file_name = path
            .file_name()
            .unwrap_or_else(|| OsStr::new("config.toml"))
            .to_os_string();
        file_name.push(suffix);
        path.with_file_name(file_name)
    }

    pub(super) fn write_file_via_temp_rename(path: &Path, content: &str) -> Result<()> {
        // 复用共享的加固原子写（temp + fsync + 带重试的 rename），避免各处重复实现，
        // 也修掉旧版 remove-then-rename 在第二步失败时目标文件消失的窗口。
        crate::fs_atomic::write_atomic(path, content)
    }
}

#[cfg(test)]
#[path = "trust_tests.rs"]
mod tests;
