//! 磁盘清理：项目里可重新生成的构建产物 / 依赖 / 缓存目录。
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DiskArtifactCategory {
    /// 编译产物：下次构建要全量重编。
    Build,
    /// 已安装的依赖：下次使用前要重新安装。
    Dependencies,
    /// 工具缓存：自动重建。
    Cache,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskArtifact {
    /// 真实路径（已解开符号链接），也是测量 / 清理时的标识。
    pub path: String,
    /// 项目里指向它的符号链接；清理时保留目录本身，链接才不会悬空。
    pub linked_from: Option<String>,
    /// 所属工作副本（主仓库或某个 worktree）。
    pub location: String,
    pub tool: String,
    pub category: DiskArtifactCategory,
    /// 所在磁盘的挂载点，对应 `DiskVolume::mount`。
    pub volume: Option<String>,
    /// 源码最近一次改动；共享的编译目录没有唯一源码，留空。
    pub project_active_ms: Option<u64>,
    /// 正在使用它的进程名；非空时不允许清理。
    pub in_use_by: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskProject {
    /// 主仓库路径；共享编译目录则是它们所在的文件夹。
    pub path: String,
    pub name: String,
    /// 不属于任何一个项目的共享编译目录。
    pub shared: bool,
    pub artifacts: Vec<DiskArtifact>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskVolume {
    pub mount: String,
    pub name: String,
    pub total_bytes: u64,
    pub available_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskCleanupReport {
    pub projects: Vec<DiskProject>,
    pub volumes: Vec<DiskVolume>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskArtifactUsage {
    /// 单独清理它能腾出的空间。
    pub size_bytes: u64,
    /// 和别处共用、单独清理腾不出来的部分（硬链接、APFS 克隆）。
    pub shared_bytes: u64,
    pub modified_ms: Option<u64>,
    /// 目录里认不出来源、清理时会保留的条目。
    pub kept: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "status"
)]
pub enum DiskCleanOutcome {
    Cleaned {
        freed_bytes: u64,
    },
    /// 有进程正在使用。
    InUse {
        process: String,
    },
    /// 不在最近一次扫描结果里，或已不再是可清理目录。
    NotCleanable,
    Failed {
        detail: String,
    },
}

/// 一个要扫描的起点。
#[derive(Debug, Clone)]
pub struct DiskScanRoot {
    pub path: String,
    /// 已登记的项目：同时扫它的 worktree 和仓库外的编译目录。
    pub registered: bool,
}
