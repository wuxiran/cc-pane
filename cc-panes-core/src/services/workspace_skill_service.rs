//! Workspace-level Agent Skills: the tier between "checked into one repo" and "installed
//! for the whole machine".
//!
//! CLIs have no notion of a workspace, so these can never be discovered natively. Instead
//! the workspace owns a plugin-shaped folder (`<workspace>/skills`, see
//! `AppPaths::workspace_skills_root`) that is mounted **per session** exactly like the
//! bundled skills: the folder goes into `CliAdapterContext::skill_mount_paths` and each adapter
//! hands it over its own way (Claude `--plugin-dir`, Codex per-skill links in the launch dir's
//! `.agents/skills`, …). Which CLIs do that comes from their `injection_profile`
//! (`skills.mount`). CLIs that cannot mount a folder get the skills inlined into the session
//! prompt when they have such a channel. Nothing is written to the user's CLI home.
//!
//! On-disk layout (a valid Claude plugin):
//! ```text
//! <workspace>/skills/
//!   .claude-plugin/plugin.json
//!   skills/<name>/SKILL.md (+ scripts/, references/ …)
//! ```

use crate::services::project_skill_service::{
    copy_dir_filtered, describe_skill_folder, has_frontmatter, list_files_relative, safe_rel_dir,
    scaffold_skill_md, validate_skill_name, walk_for_skills, ProjectSkill, ProjectSkillContent,
    PROJECT_SKILL_FILE,
};
use crate::utils::atomic_file;
use crate::utils::error::{AppError, AppResult};
use crate::utils::AppPaths;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::debug;

/// Logical root label used in `ProjectSkill.root` / ids for workspace skills.
pub const WORKSPACE_SKILL_ROOT: &str = "workspace";
const PLUGIN_DIR: &str = ".claude-plugin";
const PLUGIN_MANIFEST: &str = "plugin.json";
const SKILLS_SUBDIR: &str = "skills";

pub struct WorkspaceSkillService {
    app_paths: Arc<AppPaths>,
}

impl WorkspaceSkillService {
    pub fn new(app_paths: Arc<AppPaths>) -> Self {
        Self { app_paths }
    }

    /// Plugin root to mount (`--plugin-dir`, Codex `.agents/skills` links). `None` when the workspace has
    /// no skills yet, so callers never mount an empty (and manifest-less) folder.
    pub fn mount_root(&self, workspace_name: &str) -> Option<PathBuf> {
        let name = workspace_name.trim();
        if name.is_empty() {
            return None;
        }
        let root = self.app_paths.workspace_skills_root(name);
        let has_skill = self
            .list(name)
            .map(|skills| !skills.is_empty())
            .unwrap_or(false);
        if has_skill && root.join(PLUGIN_DIR).join(PLUGIN_MANIFEST).is_file() {
            Some(root)
        } else {
            None
        }
    }

    pub fn list(&self, workspace_name: &str) -> AppResult<Vec<ProjectSkill>> {
        let skills_dir = self.skills_dir(workspace_name)?;
        if !skills_dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        walk_for_skills(&skills_dir, &skills_dir, 0, &mut found)?;
        let mut skills: Vec<ProjectSkill> = found
            .iter()
            .filter_map(|dir| {
                describe_skill_folder(WORKSPACE_SKILL_ROOT, &skills_dir, dir, consumers())
            })
            .collect();
        skills.sort_by_key(|skill| skill.name.to_lowercase());
        debug!(workspace = %workspace_name, count = skills.len(), "svc::list_workspace_skills");
        Ok(skills)
    }

    pub fn read(
        &self,
        workspace_name: &str,
        rel_dir: &str,
    ) -> AppResult<Option<ProjectSkillContent>> {
        let skills_dir = self.skills_dir(workspace_name)?;
        let dir = skills_dir.join(safe_rel_dir(rel_dir)?);
        let skill_md = dir.join(PROJECT_SKILL_FILE);
        if !skill_md.is_file() {
            return Ok(None);
        }
        let content = std::fs::read_to_string(&skill_md)
            .map_err(|e| AppError::from(format!("Failed to read SKILL.md: {}", e)))?;
        let skill = describe_skill_folder(WORKSPACE_SKILL_ROOT, &skills_dir, &dir, consumers())
            .ok_or_else(|| AppError::from("Skill folder could not be described"))?;
        Ok(Some(ProjectSkillContent {
            skill,
            content,
            files: list_files_relative(&dir),
        }))
    }

    /// Read every skill's SKILL.md — used to inline workspace skills into a session prompt for
    /// CLIs that cannot mount the plugin folder.
    pub fn read_all(&self, workspace_name: &str) -> AppResult<Vec<ProjectSkillContent>> {
        let mut out = Vec::new();
        for skill in self.list(workspace_name)? {
            if let Some(content) = self.read(workspace_name, &skill.rel_dir)? {
                out.push(content);
            }
        }
        Ok(out)
    }

    pub fn save(&self, workspace_name: &str, name: &str, content: &str) -> AppResult<ProjectSkill> {
        let name = validate_skill_name(name)?;
        let skills_dir = self.skills_dir(workspace_name)?;
        let dir = skills_dir.join(name);
        std::fs::create_dir_all(&dir)
            .map_err(|e| AppError::from(format!("Failed to create skill folder: {}", e)))?;
        let body = if content.trim().is_empty() || !has_frontmatter(content) {
            scaffold_skill_md(name, content)
        } else {
            content.to_string()
        };
        std::fs::write(dir.join(PROJECT_SKILL_FILE), body)
            .map_err(|e| AppError::from(format!("Failed to write SKILL.md: {}", e)))?;
        self.ensure_manifest(workspace_name)?;
        describe_skill_folder(WORKSPACE_SKILL_ROOT, &skills_dir, &dir, consumers())
            .ok_or_else(|| AppError::from("Skill folder could not be described after save"))
    }

    pub fn delete(&self, workspace_name: &str, rel_dir: &str) -> AppResult<bool> {
        let dir = self
            .skills_dir(workspace_name)?
            .join(safe_rel_dir(rel_dir)?);
        if !dir.join(PROJECT_SKILL_FILE).is_file() {
            return Ok(false);
        }
        std::fs::remove_dir_all(&dir)
            .map_err(|e| AppError::from(format!("Failed to delete skill folder: {}", e)))?;
        Ok(true)
    }

    /// Copy a skill folder (project skill, user skill, external CLI skill…) into the workspace.
    pub fn import_dir(
        &self,
        workspace_name: &str,
        name: &str,
        source_dir: &Path,
        overwrite: bool,
    ) -> AppResult<ProjectSkill> {
        let name = validate_skill_name(name)?;
        if !source_dir.join(PROJECT_SKILL_FILE).is_file() {
            return Err(AppError::from(format!(
                "{} has no SKILL.md",
                source_dir.display()
            )));
        }
        let skills_dir = self.skills_dir(workspace_name)?;
        let target = skills_dir.join(name);
        if target.exists() {
            if !overwrite {
                return Err(AppError::from(format!(
                    "Skill '{}' already exists in workspace {}",
                    name, workspace_name
                )));
            }
            std::fs::remove_dir_all(&target)
                .map_err(|e| AppError::from(format!("Failed to replace skill folder: {}", e)))?;
        }
        copy_dir_filtered(source_dir, &target)?;
        self.ensure_manifest(workspace_name)?;
        describe_skill_folder(WORKSPACE_SKILL_ROOT, &skills_dir, &target, consumers())
            .ok_or_else(|| AppError::from("Imported skill folder could not be described"))
    }

    /// Target folder for installers that write files themselves (market downloads). The
    /// caller must call `finalize_external_write` afterwards so the plugin manifest exists.
    pub fn target_dir(&self, workspace_name: &str, name: &str) -> AppResult<PathBuf> {
        let name = validate_skill_name(name)?;
        Ok(self.skills_dir(workspace_name)?.join(name))
    }

    pub fn finalize_external_write(&self, workspace_name: &str) -> AppResult<()> {
        self.ensure_manifest(workspace_name)
    }

    pub fn describe(&self, workspace_name: &str, name: &str) -> AppResult<ProjectSkill> {
        let skills_dir = self.skills_dir(workspace_name)?;
        let dir = skills_dir.join(safe_rel_dir(name)?);
        describe_skill_folder(WORKSPACE_SKILL_ROOT, &skills_dir, &dir, consumers()).ok_or_else(
            || {
                AppError::from(format!(
                    "Skill '{}' not found in workspace {}",
                    name, workspace_name
                ))
            },
        )
    }

    fn skills_dir(&self, workspace_name: &str) -> AppResult<PathBuf> {
        let name = workspace_name.trim();
        if name.is_empty() || name.contains(['/', '\\']) || name.contains("..") {
            return Err(AppError::from(format!(
                "Invalid workspace name '{}'",
                workspace_name
            )));
        }
        Ok(self
            .app_paths
            .workspace_skills_root(name)
            .join(SKILLS_SUBDIR))
    }

    fn ensure_manifest(&self, workspace_name: &str) -> AppResult<()> {
        let root = self.app_paths.workspace_skills_root(workspace_name.trim());
        let path = root.join(PLUGIN_DIR).join(PLUGIN_MANIFEST);
        if path.is_file() {
            return Ok(());
        }
        let manifest = serde_json::json!({
            "name": format!("ccpanes-workspace-{}", slug(workspace_name)),
            "version": "1.0.0",
            "description": format!("CC-Panes workspace skills for '{}'", workspace_name.trim()),
            "author": { "name": "CC-Panes" },
        });
        let payload = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| AppError::from(format!("Failed to serialize plugin manifest: {}", e)))?;
        atomic_file::write_atomic(&path, &payload)
            .map_err(|e| AppError::from(format!("Failed to write {}: {}", path.display(), e)))?;
        Ok(())
    }
}

/// CLIs that receive the workspace plugin folder as a native mount (local launches).
fn consumers() -> Vec<String> {
    cc_cli_adapters::builtin_registry().skill_mount_consumers()
}

fn slug(value: &str) -> String {
    let mut out: String = value
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "workspace".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
#[path = "workspace_skill_service_tests.rs"]
mod tests;
