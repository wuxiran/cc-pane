//! 配置字段的规整、CLI 匹配与默认项互斥。

use super::LaunchProfileService;
use crate::models::launch_profile::{LaunchProfile, LaunchProfileConfig};
use std::collections::HashSet;

impl LaunchProfileService {
    pub(super) fn normalize_target_tools(target_tools: Vec<String>) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut normalized = Vec::new();
        for tool in target_tools {
            let tool = tool.trim().to_ascii_lowercase();
            if tool.is_empty() || tool == "none" || !seen.insert(tool.clone()) {
                continue;
            }
            normalized.push(tool);
            break;
        }
        normalized
    }

    pub(super) fn target_tools_overlap(left: &[String], right: &[String]) -> bool {
        if left.is_empty() || right.is_empty() {
            return true;
        }
        left.iter()
            .any(|tool| right.iter().any(|other| other == tool))
    }

    pub(super) fn profile_matches_cli(profile: &LaunchProfile, cli_tool: Option<&str>) -> bool {
        let Some(cli_tool) = cli_tool
            .map(str::trim)
            .filter(|tool| !tool.is_empty())
            .map(str::to_ascii_lowercase)
            .filter(|tool| tool != "none")
        else {
            return true;
        };
        profile.target_tools.is_empty() || profile.target_tools.iter().any(|tool| tool == &cli_tool)
    }

    pub(super) fn normalize_alias(alias: Option<String>, fallback_name: &str) -> Option<String> {
        alias
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or_else(|| Some(fallback_name.to_string()))
    }

    pub(super) fn normalize_model_id(
        provider_id: Option<&str>,
        model_id: Option<String>,
    ) -> Option<String> {
        provider_id?;
        model_id
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    /// 账号挂在供应商下面：没选供应商就没有账号。
    pub(super) fn normalize_account_id(
        provider_id: Option<&str>,
        account_id: Option<String>,
    ) -> Option<String> {
        provider_id?;
        account_id
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    pub(super) fn clear_overlapping_defaults(
        config: &mut LaunchProfileConfig,
        keep_id: &str,
        target_tools: &[String],
    ) {
        for existing in &mut config.profiles {
            if existing.id != keep_id
                && Self::target_tools_overlap(&existing.target_tools, target_tools)
            {
                existing.is_default = false;
            }
        }
    }
}
