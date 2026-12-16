use crate::models::skill_library::{SkillProvenance, SkillSourceKind};
use crate::utils::error::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const USER_SKILL_METADATA_FILE: &str = "skill.json";
pub const USER_SKILL_MARKDOWN_FILE: &str = "SKILL.md";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstalledUserSkill {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    pub content_sha256: String,
    pub installed_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    /// 来源（docs/109 第 2 批）。旧 `skill.json` 没有这个字段，按 `None` 加载。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<SkillProvenance>,
    /// 上次完整抓取确认上游已删除。
    #[serde(default, skip_serializing_if = "is_false")]
    pub gone: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl InstalledUserSkill {
    /// `folder` 来源链接的本机目录；其余来源返回 `None`（内容就在库目录里）。
    pub fn linked_path(&self) -> Option<&Path> {
        let provenance = self.provenance.as_ref()?;
        if provenance.kind != SkillSourceKind::Folder {
            return None;
        }
        provenance
            .linked_path
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(Path::new)
    }

    /// 技能文件实际所在目录：`folder` 来源指向链接目录，其余为库目录本身。
    pub fn content_dir(&self, library_dir: &Path) -> PathBuf {
        self.linked_path()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| library_dir.to_path_buf())
    }
}

#[derive(Debug, Clone)]
pub struct UserSkillContent {
    pub skill: InstalledUserSkill,
    pub content: String,
}

pub struct UserSkillService {
    user_skills_dir: PathBuf,
}

impl UserSkillService {
    pub fn new(user_skills_dir: PathBuf) -> Self {
        Self { user_skills_dir }
    }

    pub fn user_skills_dir(&self) -> &Path {
        &self.user_skills_dir
    }

    pub fn validate_skill_id(id: &str) -> AppResult<()> {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return Err(AppError::from("Skill id cannot be empty"));
        }
        if trimmed.len() > 120 || trimmed.starts_with('.') || trimmed.contains("..") {
            return Err(AppError::from("Skill id is invalid"));
        }
        if !trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        {
            return Err(AppError::from("Skill id contains unsupported characters"));
        }
        Ok(())
    }

    pub fn skill_dir_for(root: &Path, id: &str) -> AppResult<PathBuf> {
        Self::validate_skill_id(id)?;
        Ok(root.join(id))
    }

    pub fn list_from_dir(root: &Path) -> AppResult<Vec<InstalledUserSkill>> {
        if !root.exists() {
            return Ok(Vec::new());
        }

        let mut skills = Vec::new();
        for entry in std::fs::read_dir(root)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let metadata_path = path.join(USER_SKILL_METADATA_FILE);
            if !metadata_path.is_file() {
                continue;
            }
            // 先看本地 SKILL.md 再解析 metadata：半成品目录（只有 skill.json）照旧跳过，
            // 不让一个坏目录拖垮整个列表。folder 来源没有本地 SKILL.md，按链接目录算，
            // 链接目录消失时仍列出（资源库显示「文件夹不存在」）。
            let local_markdown = path.join(USER_SKILL_MARKDOWN_FILE);
            let content = std::fs::read_to_string(&metadata_path)?;
            let parsed = serde_json::from_str::<InstalledUserSkill>(&content);
            let mut skill = if local_markdown.is_file() {
                parsed.map_err(|err| {
                    AppError::from(format!("Invalid user skill metadata: {}", err))
                })?
            } else {
                match parsed {
                    Ok(skill) if skill.linked_path().is_some() => skill,
                    _ => continue,
                }
            };
            let markdown_path = skill.content_dir(&path).join(USER_SKILL_MARKDOWN_FILE);
            skill.file_path = Some(markdown_path.to_string_lossy().to_string());
            skills.push(skill);
        }

        skills.sort_by(|left, right| {
            left.name
                .to_ascii_lowercase()
                .cmp(&right.name.to_ascii_lowercase())
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(skills)
    }

    pub fn read_from_dir(root: &Path, id: &str) -> AppResult<Option<UserSkillContent>> {
        let skill_dir = Self::skill_dir_for(root, id)?;
        let metadata_path = skill_dir.join(USER_SKILL_METADATA_FILE);
        if !metadata_path.is_file() {
            return Ok(None);
        }

        let metadata = std::fs::read_to_string(&metadata_path)?;
        let mut skill: InstalledUserSkill = serde_json::from_str(&metadata)
            .map_err(|err| AppError::from(format!("Invalid user skill metadata: {}", err)))?;
        let markdown_path = skill.content_dir(&skill_dir).join(USER_SKILL_MARKDOWN_FILE);
        if !markdown_path.is_file() {
            return Ok(None);
        }
        let content = std::fs::read_to_string(&markdown_path)?;
        skill.file_path = Some(markdown_path.to_string_lossy().to_string());
        Ok(Some(UserSkillContent { skill, content }))
    }

    pub fn list_skills(&self) -> AppResult<Vec<InstalledUserSkill>> {
        Self::list_from_dir(&self.user_skills_dir)
    }

    pub fn read_skill(&self, id: &str) -> AppResult<Option<UserSkillContent>> {
        Self::read_from_dir(&self.user_skills_dir, id)
    }

    pub fn write_skill(&self, skill: &InstalledUserSkill, content: &str) -> AppResult<()> {
        let dir = Self::skill_dir_for(&self.user_skills_dir, &skill.id)?;
        std::fs::create_dir_all(&dir)?;
        Self::write_metadata(&dir, skill)?;
        std::fs::write(dir.join(USER_SKILL_MARKDOWN_FILE), content)?;
        Ok(())
    }

    /// 只写 `skill.json`（不带运行时回填的 `filePath`）。folder 来源只有这一个文件。
    pub fn write_metadata(dir: &Path, skill: &InstalledUserSkill) -> AppResult<()> {
        let mut metadata = skill.clone();
        metadata.file_path = None;
        let metadata_json = serde_json::to_string_pretty(&metadata)
            .map_err(|err| AppError::from(format!("Failed to serialize user skill: {}", err)))?;
        crate::utils::atomic_file::write_atomic(
            &dir.join(USER_SKILL_METADATA_FILE),
            metadata_json.as_bytes(),
        )
        .map_err(|err| AppError::from(format!("Failed to write user skill metadata: {}", err)))
    }

    pub fn remove_skill(&self, id: &str) -> AppResult<bool> {
        let dir = Self::skill_dir_for(&self.user_skills_dir, id)?;
        if !dir.exists() {
            return Ok(false);
        }
        std::fs::remove_dir_all(dir)?;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "user_skill_service_tests.rs"]
mod tests;
