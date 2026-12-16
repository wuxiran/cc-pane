mod config_cache;
#[cfg(test)]
mod freshness_tests;
#[cfg(test)]
mod library_mount_tests;
mod mcp;
mod mutations;
mod normalize;
mod preview;
mod session_skills;
mod skills;

use crate::models::launch_profile::{LaunchProfile, LaunchProfileConfig};
use crate::models::Workspace;
use crate::services::ExternalSkillRegistry;
#[cfg(test)]
use anyhow::Result;
use config_cache::{CachedConfig, FileStamp, RELOAD_CHECK_INTERVAL};
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 启动配置解析诊断：当用户**显式选中**的 profile 存在、却因 CLI/运行环境不匹配被
/// 静默丢弃（回落到默认配置或无）时携带的信息，供启动链路提示"所选配置未生效"。
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileResolutionDiagnostic {
    pub requested_profile_id: String,
    pub requested_profile_name: String,
    /// 请求的 profile 的 target_tools 不包含当前 CLI。
    pub cli_mismatch: bool,
    /// 恒为 false：运行配置不再区分运行位置（一份配置在本机/WSL/SSH 通用），
    /// 字段保留只为日志与前端事件的线上兼容。
    pub runtime_mismatch: bool,
    /// 实际回落使用的 profile（可能为 None，即无任何默认可用）。
    pub used_profile_id: Option<String>,
    pub used_profile_name: Option<String>,
}

pub struct LaunchProfileService {
    config_path: PathBuf,
    user_skills_dir: PathBuf,
    external_skill_registry: Arc<ExternalSkillRegistry>,
    config: Mutex<CachedConfig>,
    reload_check_interval: Duration,
    #[cfg(test)]
    persistence_writer: Option<fn(&Path, &[u8]) -> Result<()>>,
}

impl LaunchProfileService {
    pub fn new(config_path: PathBuf) -> Self {
        Self::new_with_external_skill_registry(config_path, default_external_skill_registry())
    }

    pub fn new_with_external_skill_registry(
        config_path: PathBuf,
        external_skill_registry: Arc<ExternalSkillRegistry>,
    ) -> Self {
        let stamp = FileStamp::read(&config_path);
        let config = Self::load_from_file(&config_path).unwrap_or_default();
        let user_skills_dir = config_path
            .parent()
            .map(|parent| parent.join("skills").join("user"))
            .unwrap_or_else(|| PathBuf::from("skills").join("user"));
        Self {
            config_path,
            user_skills_dir,
            external_skill_registry,
            config: Mutex::new(CachedConfig {
                config,
                stamp,
                last_check: Some(Instant::now()),
            }),
            reload_check_interval: RELOAD_CHECK_INTERVAL,
            #[cfg(test)]
            persistence_writer: None,
        }
    }

    pub fn list_profiles(&self) -> Vec<LaunchProfile> {
        self.fresh_config(false).config.profiles.clone()
    }

    pub fn get_profile(&self, id: &str) -> Option<LaunchProfile> {
        self.fresh_config(false)
            .config
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .cloned()
    }

    pub fn resolve_launch_profile(
        &self,
        profile_id: Option<&str>,
        workspace: Option<&Workspace>,
        project_id: Option<&str>,
        cli_tool: Option<&str>,
        runtime_kind: Option<&str>,
    ) -> Option<LaunchProfile> {
        self.resolve_launch_profile_with_diagnostic(
            profile_id,
            workspace,
            project_id,
            cli_tool,
            runtime_kind,
        )
        .0
    }

    /// 与 [`resolve_launch_profile`](Self::resolve_launch_profile) 相同的解析，但额外返回诊断：
    /// 当**显式传入**的 `profile_id` 对应的 profile 存在、却因 CLI 不匹配未能被选中
    /// （被静默丢弃、回落到默认或无）时，返回 `Some(ProfileResolutionDiagnostic)`。
    /// 启动链路据此提示用户"所选配置未生效"，避免 YOLO 等 profile 级设置无声失效。
    pub fn resolve_launch_profile_with_diagnostic(
        &self,
        profile_id: Option<&str>,
        workspace: Option<&Workspace>,
        project_id: Option<&str>,
        cli_tool: Option<&str>,
        // 运行配置不区分运行位置，runtime 不参与挑选；参数保留给调用方的线上兼容。
        _runtime_kind: Option<&str>,
    ) -> (Option<LaunchProfile>, Option<ProfileResolutionDiagnostic>) {
        let profiles = self.list_profiles();
        let project_profile_id = project_id.and_then(|project_id| {
            workspace.and_then(|ws| {
                ws.projects
                    .iter()
                    .find(|project| project.id == project_id)
                    .and_then(|project| project.launch_profile_id.as_deref())
            })
        });
        let candidate_id = profile_id
            .or(project_profile_id)
            .or_else(|| workspace.and_then(|ws| ws.launch_profile_id.as_deref()));

        let resolved = candidate_id
            .and_then(|id| {
                profiles
                    .iter()
                    .find(|profile| {
                        profile.id == id && Self::profile_matches_cli(profile, cli_tool)
                    })
                    .cloned()
            })
            .or_else(|| {
                profiles
                    .iter()
                    .find(|profile| {
                        profile.is_default && Self::profile_matches_cli(profile, cli_tool)
                    })
                    .cloned()
            });

        // 诊断：仅当用户「显式选中」了一个存在的 profile，但它因 CLI 不匹配
        // 未能成为 resolved（被静默丢弃）时给出信号。默认/工作区回落不触发提示。
        let diagnostic = profile_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .and_then(|id| profiles.iter().find(|profile| profile.id == id))
            .and_then(|requested| {
                if Self::profile_matches_cli(requested, cli_tool) {
                    return None;
                }
                Some(ProfileResolutionDiagnostic {
                    requested_profile_id: requested.id.clone(),
                    requested_profile_name: requested.name.clone(),
                    cli_mismatch: true,
                    runtime_mismatch: false,
                    used_profile_id: resolved.as_ref().map(|profile| profile.id.clone()),
                    used_profile_name: resolved.as_ref().map(|profile| profile.name.clone()),
                })
            });

        (resolved, diagnostic)
    }

    /// 请求没显式指定 YOLO（None = 跟随运行配置）时，按**本进程**最新的运行配置把实际生效的
    /// YOLO 算出来写进请求（`Some(..)`），其余字段不动。
    ///
    /// 用途：桌面端 / cc-panes-web 把会话交给常驻 daemon 前调用。daemon 跨桌面重启存活，
    /// 旧二进制不会热重载 launch-profiles.json，它对「默认配置开没开 YOLO」的判断可能是几天前的。
    /// 解析口径与 daemon `TerminalService` 一致：显式 profile → 工作空间 profile → 该 CLI 的默认；
    /// 都没命中时 YOLO = false（同 daemon 的 `unwrap_or(false)`）。纯 shell 不涉及 YOLO，不动。
    pub fn pin_effective_yolo_mode(
        &self,
        request: &mut crate::models::CreateSessionRequest,
        workspace: Option<&Workspace>,
    ) {
        if request.yolo_mode.is_some() {
            return;
        }
        let cli_tool = request.effective_cli_tool();
        if cli_tool == crate::models::CliTool::None {
            return;
        }
        let runtime_kind = if request.ssh.is_some() {
            "ssh"
        } else if request.wsl.is_some() {
            "wsl"
        } else {
            "local"
        };
        let resolved = self.resolve_launch_profile(
            request.launch_profile_id.as_deref(),
            workspace,
            None,
            Some(cli_tool.as_id()),
            Some(runtime_kind),
        );
        let yolo = resolved.as_ref().is_some_and(|profile| profile.yolo_mode);
        tracing::info!(
            cli = cli_tool.as_id(),
            profile = resolved.as_ref().map(|profile| profile.id.as_str()),
            yolo,
            "pinned effective YOLO from launch profiles before create"
        );
        request.yolo_mode = Some(yolo);
    }

    pub fn selected_profile_compatibility(
        &self,
        profile_id: &str,
        cli_tool: Option<&str>,
        _runtime_kind: Option<&str>,
    ) -> Option<bool> {
        self.fresh_config(false)
            .config
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .map(|profile| Self::profile_matches_cli(profile, cli_tool))
    }
}

fn default_external_skill_registry() -> Arc<ExternalSkillRegistry> {
    let mut registry = cc_cli_adapters::CliToolRegistry::new();
    registry.register(Arc::new(cc_cli_adapters::ClaudeAdapter::new()));
    registry.register(Arc::new(cc_cli_adapters::CodexAdapter::new()));
    Arc::new(ExternalSkillRegistry::new(Arc::new(registry)))
}

#[cfg(test)]
#[path = "launch_profile_service_tests.rs"]
mod tests;
