//! 会话技能：内置技能的选择与挂载、注入会话的技能提示词。

use super::skills::core_skill_ids;
use super::LaunchProfileService;
use crate::models::launch_profile::{LaunchProfile, LaunchProfileSkill, LaunchProfileSkillMode};
use crate::services::{UserSkillContent, UserSkillService};
use std::collections::{BTreeSet, HashSet};
use std::path::Path;

impl LaunchProfileService {
    pub fn should_sync_project_hooks_for_profile(profile: Option<&LaunchProfile>) -> bool {
        profile
            .map(|profile| {
                profile.skill_policy.mode != LaunchProfileSkillMode::Disabled
                    && (profile.skill_policy.include_project_skills
                        || !Self::selected_profile_skills(profile).is_empty())
            })
            .unwrap_or(true)
    }

    /// Resolve the portable bundled Skill names that should be embedded in a
    /// session prompt when the selected CLI has no native command/Skill path.
    /// The returned names use manifest form (`dispatch-task`), not UI ids
    /// (`builtin:ccpanes-dispatch-task`).
    pub fn bundled_skill_names_for_session_prompt(profile: Option<&LaunchProfile>) -> Vec<String> {
        let selected_ids = match profile {
            None => core_skill_ids().into_iter().map(|skill| skill.id).collect(),
            Some(profile)
                if profile.skill_policy.mode == LaunchProfileSkillMode::Disabled
                    || profile.skill_policy.target != "session" =>
            {
                return Vec::new();
            }
            Some(profile) => match profile.skill_policy.mode {
                LaunchProfileSkillMode::Disabled => Vec::new(),
                LaunchProfileSkillMode::Core => {
                    let disabled = profile
                        .skill_policy
                        .disabled_skill_ids
                        .iter()
                        .map(String::as_str)
                        .collect::<HashSet<_>>();
                    core_skill_ids()
                        .into_iter()
                        .filter(|skill| !disabled.contains(skill.id.as_str()))
                        .map(|skill| skill.id)
                        .collect()
                }
                LaunchProfileSkillMode::Custom => profile
                    .skill_policy
                    .enabled_skill_ids
                    .iter()
                    .filter(|id| id.starts_with("builtin:"))
                    .cloned()
                    .collect(),
            },
        };

        let mut names = Vec::new();
        let mut seen = HashSet::new();
        for id in selected_ids {
            let name = id
                .strip_prefix("builtin:ccpanes-")
                .or_else(|| id.strip_prefix("ccpanes-"));
            if let Some(name) = name.filter(|name| !name.is_empty()) {
                let name = name.to_string();
                if seen.insert(name.clone()) {
                    names.push(name);
                }
            }
        }
        names
    }

    /// 本次会话挂载哪些内置技能（docs/109 第 2 批 C）。core 模式 = 全部减去
    /// `disabledSkillIds` 里的 `builtin:*`；custom 模式 = 只挂 `enabledSkillIds` 里的 `builtin:*`。
    /// `Disabled` 模式由调用方整体跳过挂载，这里按「一个都不选」处理。
    pub fn builtin_skill_selection(
        profile: Option<&LaunchProfile>,
    ) -> crate::services::builtin_skill_sets::BuiltinSkillSelection {
        use crate::services::builtin_skill_sets::BuiltinSkillSelection;
        let builtin_names = |ids: &[String]| -> Vec<String> {
            ids.iter()
                .filter_map(|id| id.strip_prefix("builtin:"))
                .map(str::to_string)
                .collect()
        };
        let Some(profile) = profile else {
            return BuiltinSkillSelection::All;
        };
        match profile.skill_policy.mode {
            LaunchProfileSkillMode::Disabled => BuiltinSkillSelection::Only(Vec::new()),
            LaunchProfileSkillMode::Core => {
                let disabled = builtin_names(&profile.skill_policy.disabled_skill_ids);
                if disabled.is_empty() {
                    BuiltinSkillSelection::All
                } else {
                    BuiltinSkillSelection::Except(disabled)
                }
            }
            LaunchProfileSkillMode::Custom => {
                BuiltinSkillSelection::Only(builtin_names(&profile.skill_policy.enabled_skill_ids))
            }
        }
    }

    pub fn session_skill_prompt_for_profile(
        &self,
        profile: Option<&LaunchProfile>,
    ) -> Option<String> {
        self.session_skill_prompt_for_profile_with_mounted(profile, &BTreeSet::new())
    }

    /// 本次会话选中的资源库技能（`user:<id>`），供原生挂载物化（`library_skill_sets`）。
    /// 与内联的口径一致：技能关闭或 target 不是 session 时为空。
    pub fn session_library_skills(&self, profile: Option<&LaunchProfile>) -> Vec<UserSkillContent> {
        match profile {
            Some(profile)
                if profile.skill_policy.mode != LaunchProfileSkillMode::Disabled
                    && profile.skill_policy.target == "session" =>
            {
                self.selected_user_skill_contents(profile)
            }
            _ => Vec::new(),
        }
    }

    /// 同 [`Self::session_skill_prompt_for_profile`]，但 `mounted_user_ids` 里的资源库技能已经
    /// 原生挂载（CLI 按需加载正文），不再内联。
    pub fn session_skill_prompt_for_profile_with_mounted(
        &self,
        profile: Option<&LaunchProfile>,
        mounted_user_ids: &BTreeSet<String>,
    ) -> Option<String> {
        let profile = profile?;
        if profile.skill_policy.mode == LaunchProfileSkillMode::Disabled
            || profile.skill_policy.target != "session"
        {
            return None;
        }

        let profile_skills = Self::selected_profile_skills(profile);
        let user_skills: Vec<_> = self
            .selected_user_skill_contents(profile)
            .into_iter()
            .filter(|user_skill| !mounted_user_ids.contains(&user_skill.skill.id))
            .collect();
        let allowed_skills = self.allowed_skill_entries(profile);
        if profile_skills.is_empty() && user_skills.is_empty() && allowed_skills.is_empty() {
            return None;
        }

        let mut prompt = String::new();
        if !profile_skills.is_empty() || !user_skills.is_empty() {
            push_selected_skills(&mut prompt, profile_skills, user_skills);
        }
        if !allowed_skills.is_empty() {
            if !prompt.is_empty() {
                prompt.push_str("\n\n");
            }
            push_allowed_skills(&mut prompt, allowed_skills);
        }
        Some(prompt)
    }

    fn allowed_skill_entries(&self, profile: &LaunchProfile) -> Vec<AllowedSkillEntry> {
        if profile.skill_policy.mode != LaunchProfileSkillMode::Custom
            || profile.skill_policy.enabled_skill_ids.is_empty()
        {
            return Vec::new();
        }

        profile
            .skill_policy
            .enabled_skill_ids
            .iter()
            .filter_map(|id| self.allowed_skill_entry(profile, id))
            .collect()
    }

    fn allowed_skill_entry(&self, profile: &LaunchProfile, id: &str) -> Option<AllowedSkillEntry> {
        if let Some(name) = id.strip_prefix("builtin:") {
            return Some(AllowedSkillEntry::new(
                name,
                Some("CC-Panes built-in skill"),
            ));
        }
        if let Some(profile_id) = id.strip_prefix("profile:") {
            let skill = profile
                .skill_policy
                .profile_skills
                .iter()
                .find(|skill| skill.id == profile_id)?;
            return Some(AllowedSkillEntry::new(
                &skill.name,
                skill.description.as_deref(),
            ));
        }
        if let Some(user_id) = id.strip_prefix("user:") {
            let user_skill = UserSkillService::read_from_dir(&self.user_skills_dir, user_id)
                .ok()
                .flatten()?;
            return Some(AllowedSkillEntry::new(
                &user_skill.skill.name,
                user_skill.skill.description.as_deref(),
            ));
        }
        if id.starts_with("project:") {
            let name = id.rsplit(':').next().unwrap_or(id);
            return Some(AllowedSkillEntry::new(name, Some("Project command skill")));
        }
        if Self::is_external_skill_id(id) && Self::external_id_source_enabled(profile, id) {
            let skill = self.external_skill_registry.get(id).ok().flatten()?;
            return Some(AllowedSkillEntry::new(
                &skill.name,
                skill.description.as_deref(),
            ));
        }
        None
    }
}

/// 选中的自定义技能与资源库技能：名称、说明、正文。
fn push_selected_skills(
    prompt: &mut String,
    profile_skills: Vec<&LaunchProfileSkill>,
    user_skills: Vec<UserSkillContent>,
) {
    prompt.push_str(
        "<ccpanes-launch-profile-skills>\n\
         The current CC-Panes launch profile selected these session skills. \
         Follow them when they are relevant to the user's request.\n",
    );
    for skill in profile_skills {
        prompt.push_str("\n## ");
        prompt.push_str(&skill.name);
        prompt.push('\n');
        if let Some(description) = skill
            .description
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            prompt.push_str(description);
            prompt.push_str("\n\n");
        }
        prompt.push_str(skill.content.trim());
        prompt.push('\n');
    }
    for user_skill in user_skills {
        prompt.push_str("\n## ");
        prompt.push_str(&user_skill.skill.name);
        prompt.push('\n');
        if let Some(description) = user_skill
            .skill
            .description
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            prompt.push_str(description);
            prompt.push_str("\n\n");
        }
        // Directory skills ship scripts/references next to SKILL.md; tell the agent
        // where they live so relative paths in the instructions resolve.
        if let Some(dir) = user_skill
            .skill
            .file_path
            .as_deref()
            .and_then(|path| Path::new(path).parent())
        {
            prompt.push_str("Skill directory: ");
            prompt.push_str(&dir.to_string_lossy());
            prompt.push_str("\n\n");
        }
        prompt.push_str(user_skill.content.trim());
        prompt.push('\n');
    }
    prompt.push_str("</ccpanes-launch-profile-skills>");
}

/// 只列名字的允许清单，让 CLI 忽略自动加载的其他技能。
fn push_allowed_skills(prompt: &mut String, allowed_skills: Vec<AllowedSkillEntry>) {
    prompt.push_str("<allowed-skills>\n");
    prompt.push_str(
        "This session is limited to the following skills. Ignore any other skills that may be auto-loaded by the CLI.\n",
    );
    for skill in allowed_skills {
        prompt.push_str("- ");
        prompt.push_str(&skill.name);
        if let Some(description) = skill.description {
            prompt.push_str(" (");
            prompt.push_str(&description);
            prompt.push(')');
        }
        prompt.push('\n');
    }
    prompt.push_str("</allowed-skills>");
}

struct AllowedSkillEntry {
    name: String,
    description: Option<String>,
}

impl AllowedSkillEntry {
    fn new(name: &str, description: Option<&str>) -> Self {
        Self {
            name: compact_prompt_line(name),
            description: description.map(compact_prompt_line),
        }
    }
}

fn compact_prompt_line(value: &str) -> String {
    let compact = value.split_whitespace().collect::<Vec<_>>().join(" ");
    compact.chars().take(160).collect()
}
