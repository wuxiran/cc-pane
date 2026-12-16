//! 工作空间项目路径健康检查。
//!
//! worktree 被删除后，workspace.json 里的项目记录不会自动回收（`remove_worktree` 只跑 git，
//! `remove_project` 只删记录，两侧没有联动）。本模块提供批量存在性判定，供 UI 标记失效项目
//! 并让用户确认后批量清理。
//!
//! 判定结果是三态而非布尔：WSL 发行版未运行时无法区分「路径真没了」与「暂时看不到」，
//! 把这种情况判成 Missing 会诱导用户误删仍然有效的注册。

use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::models::WorkspaceProject;
use crate::utils::{canonical_project_path, repair_persisted_project_path};

/// 项目路径的存在性判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PathStatusKind {
    /// 路径存在且是目录。
    Present,
    /// 路径确定不存在，可安全清理。
    Missing,
    /// 无法验证（SSH 远程项目，或 WSL 发行版未运行）。默认不清理。
    Unverifiable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPathStatus {
    pub project_id: String,
    pub path: String,
    pub status: PathStatusKind,
}

/// 批量判定一组项目的路径存在性。
pub fn check_project_paths(projects: &[WorkspaceProject]) -> Vec<ProjectPathStatus> {
    projects
        .iter()
        .map(|project| ProjectPathStatus {
            project_id: project.id.clone(),
            path: project.path.clone(),
            status: classify_path(&project.path, project.ssh.is_some()),
        })
        .collect()
}

/// 判定单条路径。
///
/// 必须先过 `canonical_project_path`：注册路径可能以 `/mnt/d/...` 或
/// `\\wsl.localhost\Ubuntu\mnt\d\...` 形式存起来，直接 `Path::exists()` 会把合法的
/// Windows 路径判成 missing。
pub fn classify_path(path: &str, is_ssh: bool) -> PathStatusKind {
    if is_ssh {
        return PathStatusKind::Unverifiable;
    }
    if path.trim().is_empty() {
        return PathStatusKind::Missing;
    }

    let canonical = canonical_project_path(path);
    // 规范化后仍是 WSL UNC = 发行版内的原生 Linux 路径。先检查发行版状态，避免
    // `repair_persisted_project_path` 内部的目录探测反向唤醒已停止的 WSL 虚拟机。
    if is_wsl_unc_path(&canonical) && !wsl_vm_running() {
        return PathStatusKind::Unverifiable;
    }

    // `canonical_project_path` 是跨 Windows/WSL 的身份键，不一定是当前宿主可访问的路径：
    // 在 Linux/WSL 上 `/mnt/d/repo` 会变成 `D:\\repo`。存在性探测必须使用宿主可用
    // 的持久化路径修复结果，否则会把整个挂载盘误标成 Missing。
    let probe_path = repair_persisted_project_path(path);
    if Path::new(&probe_path).is_dir() {
        return PathStatusKind::Present;
    }

    PathStatusKind::Missing
}

fn is_wsl_unc_path(path: &str) -> bool {
    let slash = path.replace('\\', "/").to_ascii_lowercase();
    slash.starts_with("//wsl.localhost/") || slash.starts_with("//wsl$/")
}

#[cfg(not(test))]
fn wsl_vm_running() -> bool {
    crate::services::wsl_discovery_service::is_wsl_vm_running()
}

// 测试里不去探测真实 WSL 状态：让 UNC 分支恒走 Unverifiable，判定逻辑本身才可断言。
#[cfg(test)]
fn wsl_vm_running() -> bool {
    false
}

#[cfg(test)]
#[path = "workspace_health_tests.rs"]
mod tests;
