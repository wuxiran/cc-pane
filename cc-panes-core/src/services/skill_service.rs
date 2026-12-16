use crate::utils::error::{AppError, AppResult};
use crate::utils::error_codes as EC;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tracing::debug;

/// Skill 信息（对应 `.claude/commands/` 下的 `.md` 文件）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillInfo {
    /// 文件名（不含 .md 扩展名），即 `/命令名`
    pub name: String,
    /// Markdown 内容
    pub content: String,
    /// 文件完整路径
    pub file_path: String,
}

/// Skill 摘要（不含完整内容，用于列表展示）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSummary {
    pub name: String,
    /// 内容的前 200 字符作为摘要
    pub preview: String,
    pub file_path: String,
}

/// Skill 管理服务 — 操作项目目录下的 `.claude/commands/` 目录
#[derive(Default)]
pub struct SkillService;

impl SkillService {
    pub fn new() -> Self {
        Self
    }

    /// 获取 commands 目录路径
    fn commands_dir(project_path: &str) -> PathBuf {
        Path::new(project_path).join(".claude").join("commands")
    }

    /// 列出项目的所有 Skill（摘要）
    pub fn list_skills(&self, project_path: &str) -> AppResult<Vec<SkillSummary>> {
        debug!(project = %project_path, "svc::list_skills");
        let dir = Self::commands_dir(project_path);
        if !dir.exists() {
            return Ok(Vec::new());
        }

        let mut skills = Vec::new();
        let entries = std::fs::read_dir(&dir)
            .map_err(|e| AppError::from(format!("Failed to read commands directory: {}", e)))?;

        for entry in entries {
            let entry = entry
                .map_err(|e| AppError::from(format!("Failed to read directory entry: {}", e)))?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("md") {
                let name = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                let content = std::fs::read_to_string(&path)
                    .map_err(|e| AppError::from(format!("Failed to read skill file: {}", e)))?;
                let preview = if content.len() > 200 {
                    format!("{}...", &content[..200])
                } else {
                    content
                };
                skills.push(SkillSummary {
                    name,
                    preview,
                    file_path: path.to_string_lossy().to_string(),
                });
            }
        }

        skills.sort_by_key(|skill| skill.name.clone());
        Ok(skills)
    }

    /// 获取单个 Skill 的完整内容
    pub fn get_skill(&self, project_path: &str, name: &str) -> AppResult<Option<SkillInfo>> {
        debug!(project = %project_path, name = %name, "svc::get_skill");
        let path = Self::commands_dir(project_path).join(format!("{}.md", name));
        if !path.exists() {
            return Ok(None);
        }
        let content = std::fs::read_to_string(&path)
            .map_err(|e| AppError::from(format!("Failed to read skill file: {}", e)))?;
        Ok(Some(SkillInfo {
            name: name.to_string(),
            content,
            file_path: path.to_string_lossy().to_string(),
        }))
    }

    /// 创建或更新 Skill
    pub fn save_skill(
        &self,
        project_path: &str,
        name: &str,
        content: &str,
    ) -> AppResult<SkillInfo> {
        debug!(project = %project_path, name = %name, "svc::save_skill");
        // Validate name
        if name.trim().is_empty() {
            return Err(AppError::coded(
                EC::SKILL_NAME_EMPTY,
                "Skill name cannot be empty",
            ));
        }
        // Validate name does not contain path separators
        if name.contains('/') || name.contains('\\') || name.contains("..") {
            return Err(AppError::coded(
                EC::SKILL_NAME_PATH_SEPARATOR,
                "Skill name cannot contain path separators",
            ));
        }
        // Reject hidden file names starting with '.'
        if name.starts_with('.') {
            return Err(AppError::coded(
                EC::SKILL_NAME_DOT_PREFIX,
                "Skill name cannot start with '.'",
            ));
        }

        let dir = Self::commands_dir(project_path);
        std::fs::create_dir_all(&dir)
            .map_err(|e| AppError::from(format!("Failed to create commands directory: {}", e)))?;

        let path = dir.join(format!("{}.md", name));
        std::fs::write(&path, content)
            .map_err(|e| AppError::from(format!("Failed to write skill file: {}", e)))?;

        Ok(SkillInfo {
            name: name.to_string(),
            content: content.to_string(),
            file_path: path.to_string_lossy().to_string(),
        })
    }

    /// 删除 Skill
    pub fn delete_skill(&self, project_path: &str, name: &str) -> AppResult<bool> {
        debug!(project = %project_path, name = %name, "svc::delete_skill");
        let path = Self::commands_dir(project_path).join(format!("{}.md", name));
        if !path.exists() {
            return Ok(false);
        }
        std::fs::remove_file(&path)
            .map_err(|e| AppError::from(format!("Failed to delete skill file: {}", e)))?;
        Ok(true)
    }

    /// 跨项目复制 Skill
    pub fn copy_skill(
        &self,
        source_project: &str,
        target_project: &str,
        name: &str,
    ) -> AppResult<SkillInfo> {
        debug!(source = %source_project, target = %target_project, name = %name, "svc::copy_skill");
        let skill = self.get_skill(source_project, name)?.ok_or_else(|| {
            AppError::from(format!("Skill not found in source project: {}", name))
        })?;
        self.save_skill(target_project, name, &skill.content)
    }
}

#[cfg(test)]
#[path = "skill_service_tests.rs"]
mod tests;
