//! MCP 策略：是否注入、注入哪些服务。

use super::LaunchProfileService;
use crate::models::launch_profile::{
    LaunchProfile, LaunchProfileMcpMode, ResolvedMcpServer, SharedMcpUrls,
};
use crate::models::shared_mcp::SharedMcpConfig;
use crate::models::Workspace;
use std::collections::{HashMap, HashSet};

impl LaunchProfileService {
    /// 本次启动是否关掉**全部** MCP 注入（请求显式跳过 / 启动档 MCP 模式为 Disabled）。
    ///
    /// `include_ccpanes_mcp=false` 不再算在这里（docs/110 批 0）：它只关 ccpanes 自身，
    /// 见 [`Self::should_skip_ccpanes_mcp_for_profile`]。
    pub fn should_skip_mcp_for_profile(
        profile: Option<&LaunchProfile>,
        requested_skip_mcp: bool,
    ) -> bool {
        requested_skip_mcp
            || profile
                .map(|profile| profile.mcp_policy.mode == LaunchProfileMcpMode::Disabled)
                .unwrap_or(false)
    }

    /// 启动档是否只关掉 ccpanes 内置 MCP（共享与工作空间层照常注入）。
    pub fn should_skip_ccpanes_mcp_for_profile(profile: Option<&LaunchProfile>) -> bool {
        profile
            .map(|profile| !profile.mcp_policy.include_ccpanes_mcp)
            .unwrap_or(false)
    }

    pub fn resolve_shared_mcp_urls_for_profile(
        &self,
        profile_id: Option<&str>,
        workspace: Option<&Workspace>,
        cli_tool: Option<&str>,
        runtime_kind: Option<&str>,
        shared_urls: SharedMcpUrls,
    ) -> SharedMcpUrls {
        let Some(profile) =
            self.resolve_launch_profile(profile_id, workspace, None, cli_tool, runtime_kind)
        else {
            return shared_urls;
        };
        match profile.mcp_policy.mode {
            LaunchProfileMcpMode::Disabled => HashMap::new(),
            LaunchProfileMcpMode::Custom => {
                let allowed: HashSet<&str> = profile
                    .mcp_policy
                    .enabled_server_ids
                    .iter()
                    .map(String::as_str)
                    .collect();
                shared_urls
                    .into_iter()
                    .filter(|(name, _)| allowed.contains(name.as_str()))
                    .collect()
            }
            _ if !profile.mcp_policy.include_shared_mcp => HashMap::new(),
            _ => {
                let disabled: HashSet<&str> = profile
                    .mcp_policy
                    .disabled_server_ids
                    .iter()
                    .map(String::as_str)
                    .collect();
                shared_urls
                    .into_iter()
                    .filter(|(name, _)| !disabled.contains(name.as_str()))
                    .collect()
            }
        }
    }

    pub(super) fn default_mcp(
        shared_mcp: &SharedMcpConfig,
        running: &SharedMcpUrls,
    ) -> Vec<ResolvedMcpServer> {
        let mut servers = vec![ResolvedMcpServer {
            id: "ccpanes".to_string(),
            name: "CC-Panes MCP".to_string(),
            source: "ccpanes".to_string(),
            enabled: true,
            url: None,
        }];
        for name in shared_mcp.servers.keys() {
            servers.push(ResolvedMcpServer {
                id: name.clone(),
                name: name.clone(),
                source: "shared".to_string(),
                enabled: running.contains_key(name),
                url: running.get(name).cloned(),
            });
        }
        servers
    }

    pub(super) fn resolve_mcp(
        profile: &LaunchProfile,
        shared_mcp: &SharedMcpConfig,
        running: &SharedMcpUrls,
    ) -> Vec<ResolvedMcpServer> {
        if profile.mcp_policy.mode == LaunchProfileMcpMode::Disabled {
            return Vec::new();
        }

        let mut servers = Vec::new();
        if profile.mcp_policy.include_ccpanes_mcp {
            servers.push(ResolvedMcpServer {
                id: "ccpanes".to_string(),
                name: "CC-Panes MCP".to_string(),
                source: "ccpanes".to_string(),
                enabled: true,
                url: None,
            });
        }
        if !profile.mcp_policy.include_shared_mcp {
            return servers;
        }
        let enabled: HashSet<&str> = profile
            .mcp_policy
            .enabled_server_ids
            .iter()
            .map(String::as_str)
            .collect();
        let disabled: HashSet<&str> = profile
            .mcp_policy
            .disabled_server_ids
            .iter()
            .map(String::as_str)
            .collect();
        for name in shared_mcp.servers.keys() {
            let is_enabled = match profile.mcp_policy.mode {
                LaunchProfileMcpMode::Disabled => false,
                LaunchProfileMcpMode::Custom => enabled.contains(name.as_str()),
                LaunchProfileMcpMode::Default => !disabled.contains(name.as_str()),
            };
            servers.push(ResolvedMcpServer {
                id: name.clone(),
                name: name.clone(),
                source: "shared".to_string(),
                enabled: is_enabled && running.contains_key(name),
                url: running.get(name).cloned(),
            });
        }
        servers
    }
}
