use crate::services::WorkspaceService;
use crate::utils::{project_dirs, AppPaths};
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Plan 归档浏览（docs/98 第三批：plans 归拢到工作空间层）。
///
/// 读取顺序 = hook 的写入顺序：
/// 1. `~/.cc-panes/workspaces/<name>/plans/` —— 项目所属工作空间（hook 经
///    `CC_PANES_PLANS_DIR` 写入）
/// 2. `<data_dir>/project-cache/<key>/plans/` —— 不属于任何工作空间时的机器本地兜底
/// 3. `<project>/.ccpanes/.cache/plans/` —— 0.13.13 前的兜底位置，只读（同属 ProjectCache 层）
/// 4. `<project>/.ccpanes/plans/` —— 0.12.10 前的旧位置，只读
pub struct PlanService {
    app_paths: Arc<AppPaths>,
    workspace_service: Arc<WorkspaceService>,
}

pub const PROJECT_PLANS_CACHE_NAME: &str = "plans";

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PlanLayer {
    Workspace,
    ProjectCache,
    ProjectLegacy,
}

/// 已归档 plan 文件的元数据
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanEntry {
    /// 完整文件名
    pub file_name: String,
    /// 原始 plan 名（去掉 session 前缀和时间戳）
    pub original_name: String,
    /// 8 字符 session ID 前缀
    pub session_id: String,
    /// 归档时间（从时间戳解析的 ISO 格式）
    pub archived_at: String,
    /// 文件大小（字节）
    pub size: u64,
    /// 文件来自哪一层
    pub layer: PlanLayer,
}

impl PlanService {
    pub fn new(app_paths: Arc<AppPaths>, workspace_service: Arc<WorkspaceService>) -> Self {
        Self {
            app_paths,
            workspace_service,
        }
    }

    fn workspace_name_for_project(&self, project_path: &str) -> Option<String> {
        let target = Path::new(project_path);
        self.workspace_service
            .list_workspaces()
            .ok()?
            .into_iter()
            .find(|ws| ws.projects.iter().any(|p| Path::new(&p.path) == target))
            .map(|ws| ws.name)
    }

    /// 该项目 plan 可能存在的目录，按优先级。
    pub fn plan_dirs(&self, project_path: &str) -> Vec<(PlanLayer, PathBuf)> {
        let project = Path::new(project_path);
        let mut dirs = Vec::with_capacity(4);
        if let Some(name) = self.workspace_name_for_project(project_path) {
            dirs.push((
                PlanLayer::Workspace,
                self.app_paths.workspace_plans_dir(&name),
            ));
        }
        let [legacy_cache, legacy_top] =
            project_dirs::legacy_entries(project, PROJECT_PLANS_CACHE_NAME);
        dirs.push((
            PlanLayer::ProjectCache,
            project_dirs::machine_cache_entry(project, PROJECT_PLANS_CACHE_NAME),
        ));
        dirs.push((PlanLayer::ProjectCache, legacy_cache));
        dirs.push((PlanLayer::ProjectLegacy, legacy_top));
        dirs
    }

    fn validate_file_name(file_name: &str) -> Result<(), String> {
        if file_name.contains("..") || file_name.contains('/') || file_name.contains('\\') {
            return Err("Invalid file name".to_string());
        }
        Ok(())
    }

    fn locate(&self, project_path: &str, file_name: &str) -> Result<PathBuf, String> {
        Self::validate_file_name(file_name)?;
        self.plan_dirs(project_path)
            .into_iter()
            .map(|(_, dir)| dir.join(file_name))
            .find(|path| path.is_file())
            .ok_or_else(|| "Plan file not found".to_string())
    }

    /// 列出项目所有层的已归档 plan 文件，按时间倒序；同名文件以高优先级层为准。
    pub fn list_plans(&self, project_path: &str) -> Result<Vec<PlanEntry>, String> {
        let mut seen = HashSet::new();
        let mut entries = Vec::new();
        for (layer, dir) in self.plan_dirs(project_path) {
            if !dir.is_dir() {
                continue;
            }
            let read =
                fs::read_dir(&dir).map_err(|e| format!("Failed to read plans directory: {}", e))?;
            for entry in read.filter_map(|entry| entry.ok()) {
                let path = entry.path();
                if path.extension().map(|ext| ext == "md") != Some(true) {
                    continue;
                }
                let file_name = entry.file_name().to_string_lossy().to_string();
                if !seen.insert(file_name.clone()) {
                    continue;
                }
                let Ok(metadata) = entry.metadata() else {
                    continue;
                };
                let parsed = Self::parse_file_name(&file_name);
                entries.push(PlanEntry {
                    file_name,
                    original_name: parsed.0,
                    session_id: parsed.1,
                    archived_at: parsed.2,
                    size: metadata.len(),
                    layer,
                });
            }
        }

        // 按归档时间倒序
        entries.sort_by_cached_key(|entry| std::cmp::Reverse(entry.archived_at.clone()));

        Ok(entries)
    }

    /// 读取指定 plan 文件的内容
    pub fn get_plan_content(&self, project_path: &str, file_name: &str) -> Result<String, String> {
        let path = self.locate(project_path, file_name)?;
        fs::read_to_string(&path).map_err(|e| format!("Failed to read plan file: {}", e))
    }

    /// 删除指定的 plan 归档文件
    pub fn delete_plan(&self, project_path: &str, file_name: &str) -> Result<(), String> {
        let path = self.locate(project_path, file_name)?;
        fs::remove_file(&path).map_err(|e| format!("Failed to delete plan file: {}", e))
    }

    /// 解析归档文件名，提取原始名、session ID、时间戳
    ///
    /// 格式: `{session_prefix}_{timestamp}_{original_name}`
    /// 例: `a1b2c3d4_20260215_143052_structured-kindling-canyon.md`
    /// 或无 session: `20260215_143052_structured-kindling-canyon.md`
    fn parse_file_name(file_name: &str) -> (String, String, String) {
        let parts: Vec<&str> = file_name.splitn(4, '_').collect();

        if parts.len() >= 4 {
            // 尝试解析为 session_timestamp_original 格式
            let maybe_session = parts[0];
            let maybe_date = parts[1];
            let maybe_time = parts[2];

            // 判断第一部分是否为 session ID（非纯数字，长度 8）
            if maybe_session.len() == 8
                && !maybe_session.chars().all(|c| c.is_ascii_digit())
                && maybe_date.len() == 8
                && maybe_date.chars().all(|c| c.is_ascii_digit())
            {
                let original = parts[3..].join("_");
                let archived_at = Self::parse_timestamp(maybe_date, maybe_time);
                return (original, maybe_session.to_string(), archived_at);
            }
        }

        if parts.len() >= 3 {
            // 尝试解析为 timestamp_original 格式（无 session）
            let maybe_date = parts[0];
            let maybe_time = parts[1];

            if maybe_date.len() == 8 && maybe_date.chars().all(|c| c.is_ascii_digit()) {
                let original = parts[2..].join("_");
                let archived_at = Self::parse_timestamp(maybe_date, maybe_time);
                return (original, String::new(), archived_at);
            }
        }

        // 无法解析，返回原始文件名
        (file_name.to_string(), String::new(), String::new())
    }

    /// 从日期和时间字符串解析为 ISO 格式
    fn parse_timestamp(date_str: &str, time_str: &str) -> String {
        if date_str.len() == 8 && time_str.len() == 6 {
            format!(
                "{}-{}-{}T{}:{}:{}",
                &date_str[..4],
                &date_str[4..6],
                &date_str[6..8],
                &time_str[..2],
                &time_str[2..4],
                &time_str[4..6],
            )
        } else {
            String::new()
        }
    }
}

#[cfg(test)]
#[path = "plan_service_tests.rs"]
mod tests;
