//! Publish profiles and their default-selection changes only after durable persistence.
use super::{LaunchProfile, LaunchProfileConfig, LaunchProfileService};
use crate::models::launch_profile::LaunchProfileDraft;
use anyhow::{anyhow, Context, Result};

impl LaunchProfileService {
    fn mutate_config<T>(
        &self,
        mutate: impl FnOnce(&mut LaunchProfileConfig) -> Result<T>,
    ) -> Result<T> {
        // 强制先对齐磁盘：别的进程（daemon / web / cc-panes-ctl）刚写的改动不能被这次写入覆盖。
        let mut current = self.fresh_config(true);
        let mut candidate = current.config.clone();
        let result = mutate(&mut candidate)?;
        let content = serde_json::to_vec_pretty(&candidate)
            .with_context(|| "Failed to serialize launch profiles")?;
        self.write_config(&content)
            .with_context(|| format!("Failed to write {}", self.config_path.display()))?;
        current.config = candidate;
        self.mark_written(&mut current);
        Ok(result)
    }

    fn write_config(&self, content: &[u8]) -> Result<()> {
        #[cfg(test)]
        if let Some(writer) = self.persistence_writer {
            return writer(&self.config_path, content);
        }
        crate::utils::atomic_file::write_atomic(&self.config_path, content)
    }

    pub fn create_profile(&self, draft: LaunchProfileDraft) -> Result<LaunchProfile> {
        let now = chrono::Utc::now().to_rfc3339();
        let name = draft
            .name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| anyhow!("Launch profile name cannot be empty"))?
            .to_string();
        let native_overrides =
            crate::services::native_config::normalize_overrides(draft.native_overrides)?;
        let launch_commands = crate::models::launch_profile::normalize_launch_commands(
            draft.launch_commands.unwrap_or_default(),
        )?;
        let mut profile = LaunchProfile {
            id: uuid::Uuid::new_v4().to_string(),
            alias: Self::normalize_alias(draft.alias, &name),
            name,
            description: draft.description,
            model_id: Self::normalize_model_id(draft.provider_id.as_deref(), draft.model_id),
            provider_account_id: Self::normalize_account_id(
                draft.provider_id.as_deref(),
                draft.provider_account_id,
            ),
            provider_id: draft.provider_id,
            adapter_options: draft.adapter_options,
            target_tools: Self::normalize_target_tools(draft.target_tools),
            // 运行配置不区分运行位置：一份配置在本机 / WSL / SSH 通用，旧字段一律不落盘。
            target_runtime: None,
            yolo_mode: draft.yolo_mode,
            mcp_policy: draft.mcp_policy,
            skill_policy: draft.skill_policy,
            native_overrides,
            launch_commands,
            is_default: draft.is_default,
            created_at: now.clone(),
            updated_at: now,
        };
        self.mutate_config(|config| {
            if config.profiles.is_empty() {
                profile.is_default = true;
            }
            if profile.is_default {
                Self::clear_overlapping_defaults(config, &profile.id, &profile.target_tools);
            }
            config.profiles.push(profile.clone());
            Ok(profile)
        })
    }

    pub fn update_profile(&self, id: &str, draft: LaunchProfileDraft) -> Result<LaunchProfile> {
        self.mutate_config(|config| {
            let pos = config
                .profiles
                .iter()
                .position(|profile| profile.id == id)
                .ok_or_else(|| anyhow!("Launch profile '{}' not found", id))?;
            let name = draft
                .name
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| anyhow!("Launch profile name cannot be empty"))?
                .to_string();
            let target_tools = Self::normalize_target_tools(draft.target_tools);
            let native_overrides = draft
                .native_overrides
                .map(|overrides| {
                    crate::services::native_config::normalize_overrides(Some(overrides))
                })
                .transpose()?;
            let launch_commands = draft
                .launch_commands
                .map(crate::models::launch_profile::normalize_launch_commands)
                .transpose()?;
            if draft.is_default {
                Self::clear_overlapping_defaults(config, id, &target_tools);
            }
            let mut profile = config.profiles[pos].clone();
            profile.alias = Self::normalize_alias(draft.alias, &name);
            profile.name = name;
            profile.description = draft.description;
            profile.model_id =
                Self::normalize_model_id(draft.provider_id.as_deref(), draft.model_id);
            profile.provider_account_id =
                Self::normalize_account_id(draft.provider_id.as_deref(), draft.provider_account_id);
            profile.provider_id = draft.provider_id;
            profile.adapter_options = draft.adapter_options;
            profile.target_tools = target_tools;
            profile.target_runtime = None;
            profile.yolo_mode = draft.yolo_mode;
            profile.mcp_policy = draft.mcp_policy;
            profile.skill_policy = draft.skill_policy;
            if let Some(native_overrides) = native_overrides {
                profile.native_overrides = native_overrides;
            }
            if let Some(launch_commands) = launch_commands {
                profile.launch_commands = launch_commands;
            }
            profile.is_default = draft.is_default;
            profile.updated_at = chrono::Utc::now().to_rfc3339();
            config.profiles[pos] = profile.clone();
            Ok(profile)
        })
    }

    pub fn delete_profile(&self, id: &str) -> Result<()> {
        self.mutate_config(|config| {
            let removed_default_target = config
                .profiles
                .iter()
                .find(|profile| profile.id == id && profile.is_default)
                .map(|profile| profile.target_tools.clone());
            config.profiles.retain(|profile| profile.id != id);
            if let Some(target_tools) = removed_default_target {
                let overlaps = |profile: &LaunchProfile| {
                    Self::target_tools_overlap(&profile.target_tools, &target_tools)
                };
                if !config
                    .profiles
                    .iter()
                    .any(|profile| profile.is_default && overlaps(profile))
                {
                    if let Some(first) =
                        config.profiles.iter_mut().find(|profile| overlaps(profile))
                    {
                        first.is_default = true;
                    }
                }
            }
            Ok(())
        })
    }

    /// 从所有启动档的 `skillPolicy.enabledSkillIds` / `disabledSkillIds` 去掉这些 id
    /// （资源库删除技能时调用）。没有任何启动档引用时不写盘。返回改动的启动档数。
    pub fn remove_skill_ids_from_profiles(&self, skill_ids: &[String]) -> Result<usize> {
        let doomed: std::collections::HashSet<&str> =
            skill_ids.iter().map(String::as_str).collect();
        let references = |profile: &LaunchProfile| {
            profile
                .skill_policy
                .enabled_skill_ids
                .iter()
                .chain(profile.skill_policy.disabled_skill_ids.iter())
                .any(|id| doomed.contains(id.as_str()))
        };
        if !self.list_profiles().iter().any(references) {
            return Ok(0);
        }
        self.mutate_config(|config| {
            let mut changed = 0;
            for profile in config
                .profiles
                .iter_mut()
                .filter(|profile| references(profile))
            {
                let policy = &mut profile.skill_policy;
                policy
                    .enabled_skill_ids
                    .retain(|id| !doomed.contains(id.as_str()));
                policy
                    .disabled_skill_ids
                    .retain(|id| !doomed.contains(id.as_str()));
                profile.updated_at = chrono::Utc::now().to_rfc3339();
                changed += 1;
            }
            Ok(changed)
        })
    }

    pub fn set_default_profile(&self, id: &str) -> Result<()> {
        self.mutate_config(|config| {
            let target_tools = config
                .profiles
                .iter()
                .find(|profile| profile.id == id)
                .map(|profile| profile.target_tools.clone())
                .ok_or_else(|| anyhow!("Launch profile '{}' not found", id))?;
            Self::clear_overlapping_defaults(config, id, &target_tools);
            if let Some(profile) = config.profiles.iter_mut().find(|profile| profile.id == id) {
                profile.is_default = true;
                profile.updated_at = chrono::Utc::now().to_rfc3339();
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
