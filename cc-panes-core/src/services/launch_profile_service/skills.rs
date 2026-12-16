//! 技能解析：按启动档策略列出内置、自定义、资源库、外部与项目技能。

use super::LaunchProfileService;
use crate::models::launch_profile::{LaunchProfile, LaunchProfileSkillMode, ResolvedSkill};
use crate::models::{ExternalSkillSource, Workspace};
use crate::services::{UserSkillContent, UserSkillService};
use cc_cli_adapters::NativeSkillSource;
use std::collections::HashSet;
use std::path::Path;

impl LaunchProfileService {
    pub(super) fn resolve_base_skills(
        &self,
        profile: &LaunchProfile,
        warnings: &mut Vec<String>,
    ) -> Vec<ResolvedSkill> {
        match profile.skill_policy.mode {
            LaunchProfileSkillMode::Disabled => Vec::new(),
            LaunchProfileSkillMode::Core => self.core_base_skills(profile, warnings),
            LaunchProfileSkillMode::Custom => self.custom_base_skills(profile, warnings),
        }
    }

    /// Core 模式：默认内置技能减去禁用的，再加选中的自定义、资源库、外部技能。
    fn core_base_skills(
        &self,
        profile: &LaunchProfile,
        warnings: &mut Vec<String>,
    ) -> Vec<ResolvedSkill> {
        let disabled: HashSet<&str> = profile
            .skill_policy
            .disabled_skill_ids
            .iter()
            .map(String::as_str)
            .collect();
        let mut skills = core_skill_ids()
            .into_iter()
            .filter(|skill| !disabled.contains(skill.id.as_str()))
            .collect::<Vec<_>>();
        skills.extend(
            Self::selected_profile_skills(profile)
                .into_iter()
                .map(|skill| ResolvedSkill {
                    id: format!("profile:{}", skill.id),
                    name: skill.name.clone(),
                    source: "profile".to_string(),
                    enabled: true,
                    project_id: None,
                    project_path: None,
                }),
        );
        skills.extend(self.resolve_selected_user_skills(profile, warnings));
        skills.extend(self.resolve_external_skills(profile, warnings));
        skills
    }

    /// Custom 模式：只要勾选的技能。
    fn custom_base_skills(
        &self,
        profile: &LaunchProfile,
        warnings: &mut Vec<String>,
    ) -> Vec<ResolvedSkill> {
        let selected: HashSet<&str> = profile
            .skill_policy
            .enabled_skill_ids
            .iter()
            .map(String::as_str)
            .collect();
        let mut skills = profile
            .skill_policy
            .enabled_skill_ids
            .iter()
            .filter(|id| id.starts_with("builtin:"))
            .map(|id| ResolvedSkill {
                id: id.clone(),
                name: id.trim_start_matches("builtin:").to_string(),
                source: "builtin".to_string(),
                enabled: true,
                project_id: None,
                project_path: None,
            })
            .collect::<Vec<_>>();
        skills.extend(
            profile
                .skill_policy
                .profile_skills
                .iter()
                .filter_map(|skill| {
                    let id = format!("profile:{}", skill.id);
                    selected.contains(id.as_str()).then(|| ResolvedSkill {
                        id,
                        name: skill.name.clone(),
                        source: "profile".to_string(),
                        enabled: true,
                        project_id: None,
                        project_path: None,
                    })
                }),
        );
        skills.extend(self.resolve_selected_user_skills(profile, warnings));
        skills.extend(self.resolve_external_skills(profile, warnings));
        skills
    }

    pub(super) fn selected_profile_skills(
        profile: &LaunchProfile,
    ) -> Vec<&crate::models::launch_profile::LaunchProfileSkill> {
        match profile.skill_policy.mode {
            LaunchProfileSkillMode::Disabled => Vec::new(),
            LaunchProfileSkillMode::Core => {
                let disabled: HashSet<&str> = profile
                    .skill_policy
                    .disabled_skill_ids
                    .iter()
                    .map(String::as_str)
                    .collect();
                profile
                    .skill_policy
                    .profile_skills
                    .iter()
                    .filter(|skill| {
                        let id = format!("profile:{}", skill.id);
                        !disabled.contains(id.as_str())
                    })
                    .collect()
            }
            LaunchProfileSkillMode::Custom => {
                let selected: HashSet<&str> = profile
                    .skill_policy
                    .enabled_skill_ids
                    .iter()
                    .map(String::as_str)
                    .collect();
                profile
                    .skill_policy
                    .profile_skills
                    .iter()
                    .filter(|skill| {
                        let id = format!("profile:{}", skill.id);
                        selected.contains(id.as_str())
                    })
                    .collect()
            }
        }
    }

    fn selected_user_skill_ids(profile: &LaunchProfile) -> Vec<String> {
        if profile.skill_policy.mode == LaunchProfileSkillMode::Disabled {
            return Vec::new();
        }
        profile
            .skill_policy
            .enabled_skill_ids
            .iter()
            .filter_map(|id| id.strip_prefix("user:"))
            .filter(|id| !id.trim().is_empty())
            .map(str::to_string)
            .collect()
    }

    pub(super) fn selected_user_skill_contents(
        &self,
        profile: &LaunchProfile,
    ) -> Vec<UserSkillContent> {
        Self::selected_user_skill_ids(profile)
            .into_iter()
            .filter_map(|id| {
                UserSkillService::read_from_dir(&self.user_skills_dir, &id)
                    .ok()
                    .flatten()
            })
            .collect()
    }

    fn resolve_selected_user_skills(
        &self,
        profile: &LaunchProfile,
        warnings: &mut Vec<String>,
    ) -> Vec<ResolvedSkill> {
        let mut skills = Vec::new();
        for id in Self::selected_user_skill_ids(profile) {
            match UserSkillService::read_from_dir(&self.user_skills_dir, &id) {
                Ok(Some(user_skill)) => skills.push(ResolvedSkill {
                    id: format!("user:{}", user_skill.skill.id),
                    name: user_skill.skill.name,
                    source: "user".to_string(),
                    enabled: true,
                    project_id: None,
                    project_path: None,
                }),
                Ok(None) => warnings.push(format!("User skill '{}' is not installed", id)),
                Err(error) => {
                    warnings.push(format!("User skill '{}' could not be read: {}", id, error))
                }
            }
        }
        skills
    }

    fn resolve_external_skills(
        &self,
        profile: &LaunchProfile,
        warnings: &mut Vec<String>,
    ) -> Vec<ResolvedSkill> {
        if profile.skill_policy.mode == LaunchProfileSkillMode::Disabled {
            return Vec::new();
        }

        let selected: HashSet<&str> = profile
            .skill_policy
            .enabled_skill_ids
            .iter()
            .map(String::as_str)
            .collect();
        let disabled: HashSet<&str> = profile
            .skill_policy
            .disabled_skill_ids
            .iter()
            .map(String::as_str)
            .collect();
        let discovered = match self.external_skill_registry.list() {
            Ok(skills) => skills,
            Err(error) => {
                warnings.push(format!("External skills could not be scanned: {}", error));
                return Vec::new();
            }
        };
        let discovered_ids = discovered
            .iter()
            .map(|skill| skill.id.clone())
            .collect::<HashSet<_>>();

        let mut skills = Vec::new();
        for skill in discovered {
            if !Self::external_source_enabled(profile, &skill.source) {
                continue;
            }
            let enabled = match profile.skill_policy.mode {
                LaunchProfileSkillMode::Disabled => false,
                LaunchProfileSkillMode::Core => !disabled.contains(skill.id.as_str()),
                LaunchProfileSkillMode::Custom => selected.contains(skill.id.as_str()),
            };
            if enabled {
                skills.push(ResolvedSkill {
                    id: skill.id,
                    name: skill.name,
                    source: skill.source.resolved_source(),
                    enabled: true,
                    project_id: None,
                    project_path: None,
                });
            }
        }

        if profile.skill_policy.mode == LaunchProfileSkillMode::Custom {
            for id in selected {
                if Self::is_external_skill_id(id)
                    && Self::external_id_source_enabled(profile, id)
                    && !discovered_ids.contains(id)
                {
                    warnings.push(format!("External skill '{}' is not installed", id));
                }
            }
        }

        skills
    }

    fn external_source_enabled(profile: &LaunchProfile, source: &ExternalSkillSource) -> bool {
        // 没有开关的来源只在资源库里列出，启动档不管它们
        match NativeSkillSource::from_source_id(source.kind()) {
            Some(NativeSkillSource::Claude) => profile.skill_policy.include_external_claude_skills,
            Some(NativeSkillSource::Codex) => profile.skill_policy.include_external_codex_skills,
            Some(NativeSkillSource::Plugin) => profile.skill_policy.include_external_plugin_skills,
            None => false,
        }
    }

    pub(super) fn external_id_source_enabled(profile: &LaunchProfile, id: &str) -> bool {
        if id.starts_with("claude:") {
            profile.skill_policy.include_external_claude_skills
        } else if id.starts_with("codex:") {
            profile.skill_policy.include_external_codex_skills
        } else if id.starts_with("plugin:") {
            profile.skill_policy.include_external_plugin_skills
        } else {
            false
        }
    }

    pub(super) fn is_external_skill_id(id: &str) -> bool {
        id.starts_with("claude:") || id.starts_with("codex:") || id.starts_with("plugin:")
    }

    pub(super) fn default_skills(workspace: &Workspace) -> Vec<ResolvedSkill> {
        let _ = workspace;
        core_skill_ids()
    }

    pub(super) fn resolve_skills(
        &self,
        profile: &LaunchProfile,
        workspace: &Workspace,
        warnings: &mut Vec<String>,
    ) -> Vec<ResolvedSkill> {
        let mut skills = self.resolve_base_skills(profile, warnings);
        if profile.skill_policy.mode == LaunchProfileSkillMode::Disabled {
            return skills;
        }
        if !profile.skill_policy.include_project_skills {
            return skills;
        }
        let selected: HashSet<&str> = profile
            .skill_policy
            .enabled_skill_ids
            .iter()
            .map(String::as_str)
            .collect();
        for project in &workspace.projects {
            let commands_dir = Path::new(&project.path).join(".claude").join("commands");
            let Ok(entries) = std::fs::read_dir(commands_dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                    continue;
                }
                let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
                    continue;
                };
                let id = format!("project:{}:{}", project.id, name);
                if profile.skill_policy.mode == LaunchProfileSkillMode::Custom
                    && !selected.contains(id.as_str())
                {
                    continue;
                }
                skills.push(ResolvedSkill {
                    id,
                    name: name.to_string(),
                    source: "project".to_string(),
                    enabled: true,
                    project_id: Some(project.id.clone()),
                    project_path: Some(project.path.clone()),
                });
            }
        }
        skills
    }
}

pub(super) fn core_skill_ids() -> Vec<ResolvedSkill> {
    // 默认 core 仅保留高频几个；其他 skill 仍会发布到磁盘，
    // 用户可在 UI 切到 `mode=custom` 手动启用。
    // mcp-guide / admin 是 docs/103 把工具描述瘦身后的补充说明，必须默认带上，
    // 否则模型只能看到一句话的工具描述。
    [
        "ccpanes-launch-task",
        "ccpanes-dispatch-task",
        "ccpanes-codex",
        "ccpanes-dispatch-todos",
        "ccpanes-browse-sessions",
        "ccpanes-memory-dual-write",
        "ccpanes-mcp-guide",
        "ccpanes-admin",
    ]
    .into_iter()
    .map(|name| ResolvedSkill {
        id: format!("builtin:{}", name),
        name: name.to_string(),
        source: "builtin".to_string(),
        enabled: true,
        project_id: None,
        project_path: None,
    })
    .collect()
}
