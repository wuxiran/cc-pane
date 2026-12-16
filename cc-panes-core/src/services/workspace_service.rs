//! 工作空间服务：增删查改在本文件，其余职责按文件拆分。

use crate::models::Workspace;
use notify::RecommendedWatcher;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use tracing::warn;

mod attributes;
mod identity_migration;
mod manifest;
mod migration;
mod migration_copy;
mod migration_paths;
mod migration_plan;
mod migration_snapshot;
mod persistence;
mod projects;
mod scan;
mod store;
mod system_workspaces;
mod watcher;

pub use identity_migration::WorkspaceProjectIdentityMigrationReport;
use persistence::RegistryWriteGuard;

pub struct WorkspaceService {
    base_dir: PathBuf,
    /// 保存 watcher 引用，防止被 drop
    _watcher: Mutex<Option<RecommendedWatcher>>,
    /// debounce 线程停止标志
    watcher_stop: Arc<AtomicBool>,
}

impl WorkspaceService {
    pub fn new(base_dir: PathBuf) -> Self {
        // 确保目录存在
        if !base_dir.exists() {
            if let Err(e) = fs::create_dir_all(&base_dir) {
                warn!(
                    "Failed to create workspaces directory {}: {}",
                    base_dir.display(),
                    e
                );
            }
        }

        Self {
            base_dir,
            _watcher: Mutex::new(None),
            watcher_stop: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 获取 workspace 目录路径
    pub fn workspace_dir(&self, name: &str) -> PathBuf {
        self.base_dir.join(name)
    }

    /// 获取 workspace.json 路径
    fn workspace_json_path(&self, name: &str) -> PathBuf {
        self.workspace_dir(name).join("workspace.json")
    }

    /// 列出所有工作空间。
    ///
    /// **不变式：必须返回全量，包含已归档（`archived_at.is_some()`）的条目。**
    /// 归档的可见性过滤属于展示层，只能落在消费点（MCP 工具、前端 store）。
    ///
    /// 原因是本函数有四处调用方在做**引用检查**，看不到已归档项就会误判：
    /// - `orchestrator_service::delete_launch_profile_impl` 与
    ///   `launch_profile_commands` 的绑定检查——漏了会把仍被归档工作空间绑着的
    ///   launch profile 删掉；
    /// - [`Self::ensure_default_workspace`]——漏了会重复创建默认工作空间；
    /// - `workspace_commands` 的 `force_stop_project` 路径引用检查。
    ///
    /// 见 `list_workspaces_still_returns_archived_workspaces` 回归测试。
    pub fn list_workspaces(&self) -> Result<Vec<Workspace>, String> {
        let mut workspaces = Vec::new();

        if !self.base_dir.exists() {
            return Ok(workspaces);
        }

        let entries = fs::read_dir(&self.base_dir)
            .map_err(|e| format!("Failed to read workspaces directory: {}", e))?;

        for entry in entries {
            let entry = entry.map_err(|e| format!("Failed to read directory entry: {}", e))?;
            let path = entry.path();

            if path.is_dir() {
                let json_path = path.join("workspace.json");
                if json_path.exists() {
                    match self.read_workspace_json(&json_path) {
                        Ok(ws) => workspaces.push(ws),
                        Err(e) => warn!("Failed to read workspace.json: {}", e),
                    }
                }
            }
        }

        sort_workspaces(&mut workspaces);
        Ok(workspaces)
    }

    /// 创建新工作空间
    pub fn create_workspace(&self, name: &str, path: Option<&str>) -> Result<Workspace, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let ws_dir = self.workspace_dir(name);

        if ws_dir.exists() {
            return Err(format!("Workspace '{}' already exists", name));
        }

        // 创建目录（数据目录里的工作空间文件夹不再嵌 `.ccpanes/`：那是仓库层的概念，docs/98）
        fs::create_dir_all(&ws_dir)
            .map_err(|e| format!("Failed to create workspace directory: {}", e))?;

        // 创建 workspace.json
        let workspace = Workspace::new(name.to_string(), path.map(|s| s.to_string()));
        self.write_workspace_json_locked(name, &workspace)?;

        // 若指定了 path，在工作空间路径下生成引导文件
        if path.is_some() {
            self.init_workspace_files(&workspace)?;
        }

        self.get_workspace(name)
    }

    /// 获取工作空间
    pub fn get_workspace(&self, name: &str) -> Result<Workspace, String> {
        let json_path = self.workspace_json_path(name);

        if !json_path.exists() {
            return Err(format!("Workspace '{}' does not exist", name));
        }

        self.read_workspace_json(&json_path)
    }

    /// 重命名工作空间
    pub fn rename_workspace(&self, old_name: &str, new_name: &str) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let old_dir = self.workspace_dir(old_name);
        let new_dir = self.workspace_dir(new_name);

        if !old_dir.exists() {
            return Err(format!("Workspace '{}' does not exist", old_name));
        }

        if new_dir.exists() {
            return Err(format!(
                "WORKSPACE_NAME_DUPLICATE: Workspace '{}' already exists",
                new_name
            ));
        }

        // 重命名目录
        fs::rename(&old_dir, &new_dir).map_err(|e| format!("Failed to rename directory: {}", e))?;

        // 更新 workspace.json 中的 name
        let mut workspace = self.get_workspace(new_name)?;
        workspace.name = new_name.to_string();
        self.write_workspace_json_locked(new_name, &workspace)?;

        Ok(())
    }

    /// 删除工作空间
    pub fn delete_workspace(&self, name: &str) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let ws_dir = self.workspace_dir(name);

        if !ws_dir.exists() {
            return Err(format!("Workspace '{}' does not exist", name));
        }

        // 系统供给的工作空间不可删除（启动时会自动重建，删除只会造成困惑）
        let (is_default, is_agent_chat) = self
            .get_workspace(name)
            .map(|ws| (ws.is_default, ws.is_agent_chat))
            .unwrap_or((false, false));
        if is_default {
            return Err(format!(
                "DEFAULT_WORKSPACE_PROTECTED: Workspace '{}' is the default workspace and cannot be deleted",
                name
            ));
        }
        if is_agent_chat {
            return Err(format!(
                "AGENT_CHAT_WORKSPACE_PROTECTED: Workspace '{}' is the Agent Chat workspace and cannot be deleted",
                name
            ));
        }

        fs::remove_dir_all(&ws_dir).map_err(|e| format!("Failed to delete workspace: {}", e))?;

        Ok(())
    }
}

/// 排序：默认工作空间恒第一 → 分组（未分组殿后）→ pinned → sort_order → 创建时间
fn sort_workspaces(workspaces: &mut [Workspace]) {
    let mut group_min_orders = HashMap::<String, i32>::new();
    for workspace in workspaces.iter() {
        let Some(group) = workspace
            .group
            .as_deref()
            .map(str::trim)
            .filter(|group| !group.is_empty())
        else {
            continue;
        };
        let order = workspace.sort_order.unwrap_or(i32::MAX);
        group_min_orders
            .entry(group.to_string())
            .and_modify(|minimum| *minimum = (*minimum).min(order))
            .or_insert(order);
    }

    workspaces.sort_by(|a, b| {
        let a_group = a
            .group
            .as_deref()
            .map(str::trim)
            .filter(|group| !group.is_empty());
        let b_group = b
            .group
            .as_deref()
            .map(str::trim)
            .filter(|group| !group.is_empty());

        // 默认工作空间置顶
        b.is_default
            .cmp(&a.is_default)
            // Agent Chat 专用工作空间紧随其后：同为系统供给，恒可见、位置稳定
            .then_with(|| b.is_agent_chat.cmp(&a.is_agent_chat))
            // 有分组在前；组间按组内成员最小 sort_order 排序
            .then_with(|| match (a_group, b_group) {
                (Some(a_group), Some(b_group)) => group_min_orders[a_group]
                    .cmp(&group_min_orders[b_group])
                    .then_with(|| a_group.cmp(b_group)),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            // pinned 在前
            .then_with(|| b.pinned.cmp(&a.pinned))
            // sort_order 升序（None 排在最后）
            .then_with(|| match (a.sort_order, b.sort_order) {
                (Some(sa), Some(sb)) => sa.cmp(&sb),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            // 最后按创建时间
            .then_with(|| a.created_at.cmp(&b.created_at))
    });
}

#[cfg(test)]
#[path = "workspace_service_tests.rs"]
mod tests;
