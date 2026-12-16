#[cfg(test)]
mod freshness_tests;
#[cfg(test)]
mod library_mount_tests;
mod mutations;

use crate::models::launch_profile::{
    LaunchProfile, LaunchProfileConfig, LaunchProfileMcpMode, LaunchProfilePreviewRequest,
    LaunchProfileResolution, LaunchProfileSkillMode, ResolvedMcpServer, ResolvedSkill,
    SharedMcpUrls, SkillCompatibility,
};
use crate::models::provider::Provider;
use crate::models::shared_mcp::SharedMcpConfig;
use crate::models::ExternalSkillSource;
use crate::models::Workspace;
use crate::services::{
    adapt_plan_for_runtime, resolve_provider_plan, validate_provider_runtime,
    ProviderResolutionInput,
};
use crate::services::{ExternalSkillRegistry, UserSkillContent, UserSkillService};
use crate::utils::error::AppError;
use crate::utils::{AppResult, LaunchRuntime};
use anyhow::{Context, Result};
use cc_cli_adapters::CliToolRegistry;
use cc_cli_adapters::NativeSkillSource;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

/// 读路径上「看一眼文件有没有变」的最小间隔：常驻 daemon 每次建会话都会解析 profile，
/// 1 秒内重复 stat 没有意义。
const RELOAD_CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// 配置文件指纹（mtime + 长度），用来判断磁盘上的 launch-profiles.json 是否被别的进程改过。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

impl FileStamp {
    fn read(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        Some(Self {
            modified: metadata.modified().ok(),
            len: metadata.len(),
        })
    }
}

/// 内存里的配置 + 它对应的磁盘指纹。
///
/// 同一份 launch-profiles.json 会被多个进程各自持有一份 `LaunchProfileService`
/// （桌面端、常驻终端 daemon、cc-panes-web、cc-panes-ctl……）。daemon 为了保住会话会跨桌面重启
/// 存活好几天，只在启动时读一次就会一直用旧列表——用户在桌面端新建的默认配置（如 YOLO）
/// 永远到不了 daemon。所以读路径上按指纹变化热重载。
struct CachedConfig {
    config: LaunchProfileConfig,
    stamp: Option<FileStamp>,
    last_check: Option<Instant>,
}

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

    /// 取配置锁，并在需要时先从磁盘热重载（见 [`CachedConfig`]）。
    /// `force` 跳过节流（写入前用，避免覆盖别的进程刚写进去的改动）。
    fn fresh_config(&self, force: bool) -> MutexGuard<'_, CachedConfig> {
        let mut cached = self
            .config
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let now = Instant::now();
        let due = force
            || cached
                .last_check
                .is_none_or(|last| now.duration_since(last) >= self.reload_check_interval);
        if !due {
            return cached;
        }
        cached.last_check = Some(now);
        let Some(stamp) = FileStamp::read(&self.config_path) else {
            // 文件不见了（或暂时读不到元数据）：保留最后一份好配置。
            return cached;
        };
        if cached.stamp == Some(stamp) {
            return cached;
        }
        // 无论解析成败都记下这个指纹：坏文件不必每秒重复解析，写完后指纹会再变。
        cached.stamp = Some(stamp);
        match Self::load_from_file(&self.config_path) {
            Ok(config) => {
                tracing::info!(
                    path = %self.config_path.display(),
                    profiles = config.profiles.len(),
                    "launch profiles changed on disk; reloaded"
                );
                cached.config = config;
            }
            Err(error) => {
                tracing::warn!(
                    path = %self.config_path.display(),
                    error = %format!("{error:#}"),
                    "launch profiles changed on disk but failed to parse; keeping last good config"
                );
            }
        }
        cached
    }

    /// 本进程刚写完配置文件：记下新指纹，避免下一次读把自己的写入当成外部改动再解析一遍。
    fn mark_written(&self, cached: &mut CachedConfig) {
        cached.stamp = FileStamp::read(&self.config_path);
        cached.last_check = Some(Instant::now());
    }

    fn load_from_file(path: &Path) -> Result<LaunchProfileConfig> {
        if !path.exists() {
            return Ok(LaunchProfileConfig::default());
        }
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read {}", path.display()))?;
        if content.trim().is_empty() {
            return Ok(LaunchProfileConfig::default());
        }
        let mut config: LaunchProfileConfig =
            serde_json::from_str(&content).with_context(|| "Failed to parse launch profiles")?;
        Self::migrate_to_runtime_agnostic(&mut config);
        Ok(config)
    }

    /// 运行配置不再区分运行位置：一份配置在本机 / WSL / SSH 通用，环境差异由启动链路适配。
    /// 旧数据可能按运行位置各存了一份默认（如「本机默认」+「WSL 默认」），清掉 runtime 后
    /// 同一 CLI 会出现多个默认——只保留一个：原本不限运行位置的优先，其次是本机的，再其次按顺序。
    /// 只改内存；下次任何写入时随整份配置落盘。返回是否有改动。
    pub(crate) fn migrate_to_runtime_agnostic(config: &mut LaunchProfileConfig) -> bool {
        let mut changed = false;
        let rank = |runtime: Option<&str>| match runtime {
            None => 0,
            Some("local") => 1,
            Some(_) => 2,
        };
        let mut defaults: Vec<usize> = config
            .profiles
            .iter()
            .enumerate()
            .filter(|(_, profile)| profile.is_default)
            .map(|(index, _)| index)
            .collect();
        defaults.sort_by_key(|&index| {
            (
                rank(config.profiles[index].target_runtime.as_deref()),
                index,
            )
        });
        let mut kept: Vec<Vec<String>> = Vec::new();
        for index in defaults {
            let tools = config.profiles[index].target_tools.clone();
            if kept
                .iter()
                .any(|kept_tools| Self::target_tools_overlap(kept_tools, &tools))
            {
                config.profiles[index].is_default = false;
                changed = true;
            } else {
                kept.push(tools);
            }
        }
        for profile in &mut config.profiles {
            if profile.target_runtime.take().is_some() {
                changed = true;
            }
        }
        changed
    }

    fn normalize_target_tools(target_tools: Vec<String>) -> Vec<String> {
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

    fn target_tools_overlap(left: &[String], right: &[String]) -> bool {
        if left.is_empty() || right.is_empty() {
            return true;
        }
        left.iter()
            .any(|tool| right.iter().any(|other| other == tool))
    }

    fn profile_matches_cli(profile: &LaunchProfile, cli_tool: Option<&str>) -> bool {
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

    fn normalize_alias(alias: Option<String>, fallback_name: &str) -> Option<String> {
        alias
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or_else(|| Some(fallback_name.to_string()))
    }

    fn normalize_model_id(provider_id: Option<&str>, model_id: Option<String>) -> Option<String> {
        provider_id?;
        model_id
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    /// 账号挂在供应商下面：没选供应商就没有账号。
    fn normalize_account_id(
        provider_id: Option<&str>,
        account_id: Option<String>,
    ) -> Option<String> {
        provider_id?;
        account_id
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    fn clear_overlapping_defaults(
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
        if !allowed_skills.is_empty() {
            if !prompt.is_empty() {
                prompt.push_str("\n\n");
            }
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
        Some(prompt)
    }

    pub fn resolve_profile(
        &self,
        request: &LaunchProfilePreviewRequest,
        workspaces: &[Workspace],
        _providers: &[Provider],
        shared_mcp: &SharedMcpConfig,
        running_mcp_urls: &SharedMcpUrls,
    ) -> LaunchProfileResolution {
        let workspace = request
            .workspace_name
            .as_deref()
            .and_then(|name| workspaces.iter().find(|ws| ws.name == name));
        let profile_id = if request.use_system_default {
            None
        } else {
            request
                .profile_id
                .as_deref()
                .or_else(|| {
                    request.project_id.as_deref().and_then(|project_id| {
                        workspace.and_then(|ws| {
                            ws.projects
                                .iter()
                                .find(|project| project.id == project_id)
                                .and_then(|project| project.launch_profile_id.as_deref())
                        })
                    })
                })
                .or_else(|| workspace.and_then(|ws| ws.launch_profile_id.as_deref()))
        };
        let cli_tool = request.cli_tool.as_deref();
        let runtime_kind = request.runtime_kind.as_deref();
        let profile = if request.use_system_default {
            None
        } else {
            self.resolve_launch_profile(
                request.profile_id.as_deref(),
                workspace,
                request.project_id.as_deref(),
                cli_tool,
                runtime_kind,
            )
        };

        let mut warnings = Vec::new();
        if let Some(id) = profile_id {
            match self.selected_profile_compatibility(id, cli_tool, runtime_kind) {
                Some(true) if profile.as_ref().map(|p| p.id.as_str()) != Some(id) => {
                    warnings.push(format!("Launch profile '{}' was not selected", id));
                }
                Some(false) => warnings.push(format!(
                    "Launch profile '{}' is not compatible with {} in {}",
                    id,
                    cli_tool.unwrap_or("current CLI"),
                    runtime_kind.unwrap_or("current runtime")
                )),
                None => warnings.push(format!("Launch profile '{}' was not found", id)),
                _ => {}
            }
        }

        let mcp_servers = match profile.as_ref() {
            Some(profile) => Self::resolve_mcp(profile, shared_mcp, running_mcp_urls),
            None => Self::default_mcp(shared_mcp, running_mcp_urls),
        };
        let skills = match (profile.as_ref(), workspace) {
            (Some(profile), Some(workspace)) => {
                self.resolve_skills(profile, workspace, &mut warnings)
            }
            (Some(profile), None) => self.resolve_base_skills(profile, &mut warnings),
            (None, Some(workspace)) => Self::default_skills(workspace),
            (None, None) => core_skill_ids(),
        };

        LaunchProfileResolution {
            profile_id: profile.as_ref().map(|profile| profile.id.clone()),
            profile_name: if request.use_system_default {
                Some("System Default".to_string())
            } else {
                profile.as_ref().map(|profile| profile.name.clone())
            },
            profile_alias: if request.use_system_default {
                Some("系统默认配置".to_string())
            } else {
                profile.as_ref().map(|profile| {
                    profile
                        .alias
                        .clone()
                        .unwrap_or_else(|| profile.name.clone())
                })
            },
            // Provider precedence and validation are projected by the command through the
            // shared provider resolver used by create_session.
            provider_id: None,
            provider_account_id: None,
            provider_name: None,
            provider_account_name: None,
            model_id: None,
            model_label: None,
            model_source: None,
            mcp_servers,
            skills,
            skill_compatibility: None,
            degraded: !warnings.is_empty(),
            warnings,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resolve_profile_with_provider(
        &self,
        request: &LaunchProfilePreviewRequest,
        workspaces: &[Workspace],
        providers: &[Provider],
        default_provider_id: Option<&str>,
        shared_mcp: &SharedMcpConfig,
        running_mcp_urls: &SharedMcpUrls,
        registry: &CliToolRegistry,
    ) -> AppResult<LaunchProfileResolution> {
        let mut resolution =
            self.resolve_profile(request, workspaces, providers, shared_mcp, running_mcp_urls);
        let workspace = request
            .workspace_name
            .as_deref()
            .and_then(|name| workspaces.iter().find(|workspace| workspace.name == name));
        let profile = resolution
            .profile_id
            .as_deref()
            .and_then(|id| self.get_profile(id));
        let cli_tool = preview_cli_tool(request.cli_tool.as_deref())?;
        let mut provider_plan = resolve_provider_plan(
            ProviderResolutionInput {
                cli_tool,
                selection: request.provider_selection,
                requested_provider_id: request.provider_id.as_deref(),
                requested_model_id: request.model_id.as_deref(),
                profile_provider_id: profile
                    .as_ref()
                    .and_then(|profile| profile.provider_id.as_deref()),
                profile_model_id: profile
                    .as_ref()
                    .and_then(|profile| profile.model_id.as_deref()),
                workspace_provider_id: workspace
                    .and_then(|workspace| workspace.provider_id.as_deref()),
                requested_account_id: request.provider_account_id.as_deref(),
                profile_account_id: profile
                    .as_ref()
                    .and_then(|profile| profile.provider_account_id.as_deref()),
                workspace_account_id: workspace
                    .and_then(|workspace| workspace.provider_account_id.as_deref()),
                default_provider_id,
                adapter_options: profile.as_ref().map(|profile| &profile.adapter_options),
            },
            providers,
            registry,
        )?;
        if let Some(runtime) = preview_runtime(request.runtime_kind.as_deref())? {
            let account_requested = request
                .provider_account_id
                .as_deref()
                .is_some_and(|id| !id.trim().is_empty());
            if let Some(note) =
                adapt_plan_for_runtime(&mut provider_plan, runtime, cli_tool, account_requested)
            {
                resolution.warnings.push(note);
            }
            validate_provider_runtime(&provider_plan, runtime, cli_tool)?;
        }
        resolution.provider_id = provider_plan
            .provider
            .as_ref()
            .map(|provider| provider.id.clone());
        resolution.provider_name = provider_plan
            .provider
            .as_ref()
            .map(|provider| provider.name.clone());
        resolution.provider_account_id = provider_plan.account_id.clone();
        resolution.provider_account_name = provider_plan.provider.as_ref().and_then(|provider| {
            provider
                .resolve_account(provider_plan.account_id.as_deref(), cli_tool.as_id())
                .map(|account| account.name.clone())
        });
        resolution.model_id = provider_plan.model_id.clone();
        resolution.model_label = provider_plan.model_label.clone();
        resolution.model_source = Some(provider_plan.model_source.as_str().to_string());
        resolution.skill_compatibility = resolve_skill_compatibility(
            cli_tool,
            profile.as_ref(),
            &resolution.mcp_servers,
            registry,
        );
        Ok(resolution)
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

    fn default_mcp(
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

    fn resolve_mcp(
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

    fn resolve_base_skills(
        &self,
        profile: &LaunchProfile,
        warnings: &mut Vec<String>,
    ) -> Vec<ResolvedSkill> {
        match profile.skill_policy.mode {
            LaunchProfileSkillMode::Disabled => Vec::new(),
            LaunchProfileSkillMode::Core => {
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
            LaunchProfileSkillMode::Custom => {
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
        }
    }

    fn selected_profile_skills(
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

    fn selected_user_skill_contents(&self, profile: &LaunchProfile) -> Vec<UserSkillContent> {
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

    fn external_source_enabled(profile: &LaunchProfile, source: &ExternalSkillSource) -> bool {
        // 没有开关的来源只在资源库里列出，启动档不管它们
        match NativeSkillSource::from_source_id(source.kind()) {
            Some(NativeSkillSource::Claude) => profile.skill_policy.include_external_claude_skills,
            Some(NativeSkillSource::Codex) => profile.skill_policy.include_external_codex_skills,
            Some(NativeSkillSource::Plugin) => profile.skill_policy.include_external_plugin_skills,
            None => false,
        }
    }

    fn external_id_source_enabled(profile: &LaunchProfile, id: &str) -> bool {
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

    fn is_external_skill_id(id: &str) -> bool {
        id.starts_with("claude:") || id.starts_with("codex:") || id.starts_with("plugin:")
    }

    fn default_skills(workspace: &Workspace) -> Vec<ResolvedSkill> {
        let _ = workspace;
        core_skill_ids()
    }

    fn resolve_skills(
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

fn preview_cli_tool(value: Option<&str>) -> AppResult<crate::models::CliTool> {
    use crate::models::CliTool;

    let raw = value.unwrap_or("none").trim();
    let normalized = raw.to_ascii_lowercase();
    let cli_tool = CliTool::from_id(&normalized).ok_or_else(|| {
        AppError::coded_with_params(
            "PROVIDER_UNSUPPORTED",
            format!("Unknown CLI tool '{raw}'"),
            HashMap::from([("cliTool".to_string(), raw.to_string())]),
        )
    })?;
    Ok(cli_tool)
}

fn preview_runtime(value: Option<&str>) -> AppResult<Option<LaunchRuntime>> {
    let runtime = match value {
        None => None,
        Some("local") => Some(LaunchRuntime::Local),
        Some("wsl") => Some(LaunchRuntime::Wsl),
        Some("ssh") => Some(LaunchRuntime::Ssh),
        Some(other) => {
            return Err(AppError::coded_with_params(
                "PROVIDER_UNSUPPORTED",
                format!("Unknown launch runtime '{other}'"),
                HashMap::from([("runtimeKind".to_string(), other.to_string())]),
            ));
        }
    };
    Ok(runtime)
}

fn resolve_skill_compatibility(
    requested_cli_tool: crate::models::CliTool,
    profile: Option<&LaunchProfile>,
    mcp_servers: &[ResolvedMcpServer],
    registry: &CliToolRegistry,
) -> Option<SkillCompatibility> {
    let cli_tool = match requested_cli_tool {
        crate::models::CliTool::None => profile.and_then(|profile| {
            (profile.target_tools.len() == 1).then(|| profile.target_tools[0].clone())
        }),
        _ => Some(requested_cli_tool.as_id().to_string()),
    }?;

    let Some(adapter) = registry.get(&cli_tool) else {
        return Some(SkillCompatibility {
            cli_tool,
            reason: Some("cliNotRegistered".to_string()),
            ..Default::default()
        });
    };

    let delivery_modes = adapter.skill_delivery_modes();
    // 能否送达读注入描述（docs/110 批 0）：投递模式非空不等于真的有人消费——jcode 声明了
    // NativeSkill，但没人写 `~/.jcode/skills`，此前 UI 据此误报「可用」。
    let can_use_portable_skills = adapter.injection_profile().skills.deliverable();
    let ccpanes_mcp_enabled = mcp_servers
        .iter()
        .any(|server| server.id == "ccpanes" && server.enabled);
    let can_control_orchestration = adapter.capabilities().supports_mcp && ccpanes_mcp_enabled;
    let reason = if !can_use_portable_skills {
        Some("noSkillDelivery".to_string())
    } else if !adapter.capabilities().supports_mcp {
        Some("mcpUnsupported".to_string())
    } else if !ccpanes_mcp_enabled {
        Some("ccpanesMcpDisabled".to_string())
    } else {
        None
    };

    Some(SkillCompatibility {
        cli_tool,
        delivery_modes,
        can_use_portable_skills,
        can_control_orchestration,
        can_report_result: adapter.can_report_task_result() && ccpanes_mcp_enabled,
        reason,
    })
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

fn default_external_skill_registry() -> Arc<ExternalSkillRegistry> {
    let mut registry = cc_cli_adapters::CliToolRegistry::new();
    registry.register(Arc::new(cc_cli_adapters::ClaudeAdapter::new()));
    registry.register(Arc::new(cc_cli_adapters::CodexAdapter::new()));
    Arc::new(ExternalSkillRegistry::new(Arc::new(registry)))
}

fn core_skill_ids() -> Vec<ResolvedSkill> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::launch_profile::{LaunchProfileDraft, LaunchProviderSelection};
    use crate::models::provider::ProviderType;
    use crate::models::shared_mcp::SharedMcpConfig;
    use crate::models::CliTool;

    fn provider(id: &str) -> Provider {
        // 归一成账号结构（与 `ProviderService::list_providers()` 的产出一致）。
        crate::services::ProviderService::normalize_legacy_provider(Provider {
            id: id.to_string(),
            name: id.to_string(),
            provider_type: ProviderType::Anthropic,
            api_key: Some("test-secret".to_string()),
            base_url: None,
            region: None,
            project_id: None,
            aws_profile: None,
            config_dir: None,
            models: Vec::new(),
            default_model_id: None,
            codex_wire_api: None,
            is_default: false,
            ..Provider::default()
        })
        .expect("test provider should normalize")
    }

    fn test_service() -> LaunchProfileService {
        test_service_with_external_roots(Vec::new(), None)
    }

    fn test_service_with_external_roots(
        skill_roots: Vec<(String, PathBuf)>,
        plugins_root: Option<PathBuf>,
    ) -> LaunchProfileService {
        let dir = std::env::temp_dir().join(format!(
            "cc-panes-launch-profile-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("launch-profiles.json");
        let plugins_root = plugins_root.unwrap_or_else(|| dir.join("plugins"));
        let external_skill_registry = Arc::new(ExternalSkillRegistry::with_roots_for_test(
            skill_roots,
            plugins_root,
        ));
        LaunchProfileService::new_with_external_skill_registry(path, external_skill_registry)
    }

    fn write_external_skill(root: &Path, id: &str, content: &str) {
        let dir = root.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), content).unwrap();
    }

    fn workspace(profile_id: &str) -> Workspace {
        let mut workspace = Workspace::new("workspace".to_string(), Some("/tmp/workspace".into()));
        workspace.provider_id = Some("workspace-provider".into());
        workspace.launch_profile_id = Some(profile_id.into());
        workspace
    }

    fn shared_mcp_config() -> SharedMcpConfig {
        let mut config = SharedMcpConfig::default();
        config.servers.insert(
            "context7".into(),
            crate::models::shared_mcp::SharedMcpServerConfig {
                command: "npx".into(),
                args: vec!["-y".into(), "@upstash/context7-mcp".into()],
                env: HashMap::new(),
                shared: true,
                port: 3100,
                bridge_mode: Default::default(),
                remote: None,
            },
        );
        config
    }

    #[test]
    fn resolve_profile_defers_provider_projection_to_shared_resolver() {
        let service = test_service();
        let profile = service
            .create_profile(LaunchProfileDraft {
                name: Some("Profile".into()),
                alias: None,
                description: None,
                provider_id: Some("profile-provider".into()),
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: Vec::new(),
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: Default::default(),
                native_overrides: Default::default(),
                is_default: false,
            })
            .unwrap();
        let workspace = workspace(&profile.id);
        let providers = vec![
            provider("explicit-provider"),
            provider("profile-provider"),
            provider("workspace-provider"),
        ];
        let request = LaunchProfilePreviewRequest {
            profile_id: Some(profile.id),
            use_system_default: false,
            workspace_name: Some(workspace.name.clone()),
            project_id: None,
            provider_id: Some("explicit-provider".into()),
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("claude".to_string()),
            runtime_kind: None,
        };

        let workspaces = [workspace];
        let resolution = service.resolve_profile(
            &request,
            &workspaces,
            &providers,
            &SharedMcpConfig::default(),
            &HashMap::new(),
        );

        assert_eq!(resolution.provider_id, None);
        assert_eq!(resolution.provider_name, None);
        assert!(!resolution.degraded);

        let projected = service
            .resolve_profile_with_provider(
                &request,
                &workspaces,
                &providers,
                None,
                &SharedMcpConfig::default(),
                &HashMap::new(),
                &CliToolRegistry::with_builtin_adapters(),
            )
            .unwrap();
        assert_eq!(projected.provider_id.as_deref(), Some("explicit-provider"));
        assert_eq!(
            projected.provider_name.as_deref(),
            Some("explicit-provider")
        );
    }

    #[test]
    fn preview_reports_portable_skill_and_orchestration_support_for_ccpanes_mcp() {
        let service = test_service();
        let request = LaunchProfilePreviewRequest {
            profile_id: None,
            use_system_default: true,
            workspace_name: None,
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("claude".into()),
            runtime_kind: None,
        };

        let resolution = service
            .resolve_profile_with_provider(
                &request,
                &[],
                &[],
                None,
                &SharedMcpConfig::default(),
                &HashMap::new(),
                &CliToolRegistry::with_builtin_adapters(),
            )
            .unwrap();
        let compatibility = resolution
            .skill_compatibility
            .expect("compatibility preview");

        assert_eq!(compatibility.cli_tool, "claude");
        assert!(compatibility.can_use_portable_skills);
        assert!(compatibility.can_control_orchestration);
        assert!(compatibility.can_report_result);
        assert!(compatibility.reason.is_none());
        assert_eq!(
            compatibility.delivery_modes,
            vec![
                cc_cli_adapters::SkillDeliveryMode::NativeCommand,
                cc_cli_adapters::SkillDeliveryMode::NativeSkill,
                cc_cli_adapters::SkillDeliveryMode::SessionPrompt,
            ]
        );
        assert!(!resolution.degraded);
    }

    #[test]
    fn preview_cli_tool_normalizes_case_and_whitespace() {
        assert_eq!(preview_cli_tool(Some("  CoDeX ")).unwrap(), CliTool::Codex);
        assert_eq!(preview_cli_tool(Some(" Pi ")).unwrap(), CliTool::Pi);
        assert_eq!(preview_cli_tool(Some(" NONE ")).unwrap(), CliTool::None);
    }

    #[test]
    fn profile_matching_normalizes_cli_case_and_whitespace() {
        let service = test_service();
        let profile = mk_profile(&service, "Codex Default", &["codex"], None, false, true);
        let (resolved, diagnostic) = service.resolve_launch_profile_with_diagnostic(
            Some(&profile.id),
            None,
            None,
            Some("  CoDeX "),
            Some("local"),
        );

        assert_eq!(
            resolved.as_ref().map(|profile| profile.id.as_str()),
            Some(profile.id.as_str())
        );
        assert!(diagnostic.is_none());
    }

    #[test]
    fn preview_keeps_portable_skill_delivery_when_ccpanes_mcp_is_disabled() {
        let service = test_service();
        let profile = service
            .create_profile(LaunchProfileDraft {
                name: Some("No CC-Panes MCP".into()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: vec!["claude".into()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: crate::models::launch_profile::LaunchProfileMcpPolicy {
                    include_ccpanes_mcp: false,
                    ..Default::default()
                },
                skill_policy: Default::default(),
                native_overrides: Default::default(),
                is_default: false,
            })
            .unwrap();
        let request = LaunchProfilePreviewRequest {
            profile_id: Some(profile.id),
            use_system_default: false,
            workspace_name: None,
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("claude".into()),
            runtime_kind: None,
        };

        let resolution = service
            .resolve_profile_with_provider(
                &request,
                &[],
                &[],
                None,
                &SharedMcpConfig::default(),
                &HashMap::new(),
                &CliToolRegistry::with_builtin_adapters(),
            )
            .unwrap();
        let compatibility = resolution
            .skill_compatibility
            .expect("compatibility preview");

        assert!(compatibility.can_use_portable_skills);
        assert!(!compatibility.can_control_orchestration);
        assert!(!compatibility.can_report_result);
        assert_eq!(compatibility.reason.as_deref(), Some("ccpanesMcpDisabled"));
        assert!(!resolution.degraded);
    }

    fn mk_profile(
        service: &LaunchProfileService,
        name: &str,
        tools: &[&str],
        runtime: Option<&str>,
        yolo: bool,
        is_default: bool,
    ) -> LaunchProfile {
        service
            .create_profile(LaunchProfileDraft {
                name: Some(name.into()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: tools.iter().map(|tool| tool.to_string()).collect(),
                target_runtime: runtime.map(str::to_string),
                yolo_mode: yolo,
                mcp_policy: Default::default(),
                skill_policy: Default::default(),
                native_overrides: Default::default(),
                is_default,
            })
            .unwrap()
    }

    #[test]
    fn diagnostic_none_when_explicit_profile_matches_cli() {
        let service = test_service();
        let codex = mk_profile(&service, "Codex YOLO", &["codex"], None, true, false);
        let (resolved, diag) = service.resolve_launch_profile_with_diagnostic(
            Some(&codex.id),
            None,
            None,
            Some("codex"),
            Some("local"),
        );
        assert_eq!(
            resolved.as_ref().map(|profile| profile.yolo_mode),
            Some(true)
        );
        assert!(diag.is_none());
    }

    #[test]
    fn diagnostic_flags_cli_mismatch_and_yolo_not_applied() {
        let service = test_service();
        // 用户在 codex-only 的 profile 上开了 YOLO
        let codex_yolo = mk_profile(&service, "Codex YOLO", &["codex"], None, true, false);
        // 存在一个 claude 默认（无 YOLO）供回落
        mk_profile(&service, "Claude Default", &["claude"], None, false, true);
        // 显式选中 codex-yolo，但本次启动的是 claude
        let (resolved, diag) = service.resolve_launch_profile_with_diagnostic(
            Some(&codex_yolo.id),
            None,
            None,
            Some("claude"),
            Some("local"),
        );
        // 关键：静默回落到 claude 默认 → YOLO 未生效
        assert_eq!(
            resolved.as_ref().map(|profile| profile.yolo_mode),
            Some(false)
        );
        let diag = diag.expect("显式 profile 因 CLI 不匹配被丢弃时应给出诊断");
        assert!(diag.cli_mismatch);
        assert!(!diag.runtime_mismatch);
        assert_eq!(diag.requested_profile_id, codex_yolo.id);
        assert_eq!(diag.used_profile_name.as_deref(), Some("Claude Default"));
    }

    /// 一份配置多处通用：显式选中的配置在本机 / WSL / SSH 都生效，不再因运行位置被丢弃。
    #[test]
    fn explicit_profile_applies_in_every_runtime() {
        let service = test_service();
        let profile = mk_profile(&service, "Codex", &["codex"], Some("local"), true, false);
        for runtime in ["local", "wsl", "ssh"] {
            let (resolved, diag) = service.resolve_launch_profile_with_diagnostic(
                Some(&profile.id),
                None,
                None,
                Some("codex"),
                Some(runtime),
            );
            assert_eq!(
                resolved.map(|p| p.id),
                Some(profile.id.clone()),
                "{runtime}"
            );
            assert!(diag.is_none(), "{runtime}");
        }
    }

    #[test]
    fn diagnostic_none_without_explicit_selection() {
        let service = test_service();
        // 只有默认、无显式选择：即便走默认回落也不应打扰用户
        mk_profile(&service, "Claude Default", &["claude"], None, false, true);
        let (_resolved, diag) = service.resolve_launch_profile_with_diagnostic(
            None,
            None,
            None,
            Some("claude"),
            Some("local"),
        );
        assert!(diag.is_none());
    }

    #[test]
    fn per_cli_defaults_apply_yolo_independently() {
        // 印证用户想要的用法：codex 默认开 YOLO、claude 默认关，各自独立生效、互不干扰。
        let service = test_service();
        mk_profile(&service, "Codex Default", &["codex"], None, true, true);
        mk_profile(&service, "Claude Default", &["claude"], None, false, true);
        let (codex_res, codex_diag) = service.resolve_launch_profile_with_diagnostic(
            None,
            None,
            None,
            Some("codex"),
            Some("local"),
        );
        let (claude_res, claude_diag) = service.resolve_launch_profile_with_diagnostic(
            None,
            None,
            None,
            Some("claude"),
            Some("local"),
        );
        assert_eq!(codex_res.map(|profile| profile.yolo_mode), Some(true));
        assert_eq!(claude_res.map(|profile| profile.yolo_mode), Some(false));
        assert!(codex_diag.is_none() && claude_diag.is_none());
    }

    #[test]
    fn resolve_profile_none_selection_skips_all_provider_fallbacks() {
        let service = test_service();
        let profile = service
            .create_profile(LaunchProfileDraft {
                name: Some("Profile".into()),
                alias: None,
                description: None,
                provider_id: Some("profile-provider".into()),
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: Vec::new(),
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: Default::default(),
                native_overrides: Default::default(),
                is_default: false,
            })
            .unwrap();
        let workspace = workspace(&profile.id);
        let request = LaunchProfilePreviewRequest {
            profile_id: Some(profile.id),
            use_system_default: false,
            workspace_name: Some(workspace.name.clone()),
            project_id: None,
            provider_id: Some("explicit-provider".into()),
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::None,
            cli_tool: None,
            runtime_kind: None,
        };

        let resolution = service.resolve_profile(
            &request,
            &[workspace],
            &[provider("explicit-provider"), provider("profile-provider")],
            &SharedMcpConfig::default(),
            &HashMap::new(),
        );

        assert_eq!(resolution.provider_id, None);
        assert_eq!(resolution.provider_name, None);
        assert!(!resolution.degraded);
    }

    #[test]
    fn resolve_profile_system_default_ignores_custom_default_profile() {
        let service = test_service();
        service
            .create_profile(LaunchProfileDraft {
                name: Some("Custom Default".into()),
                alias: None,
                description: None,
                provider_id: Some("profile-provider".into()),
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: Vec::new(),
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: Default::default(),
                native_overrides: Default::default(),
                is_default: true,
            })
            .unwrap();
        let mut workspace = Workspace::new("workspace".to_string(), Some("/tmp/workspace".into()));
        workspace.provider_id = Some("workspace-provider".into());
        let request = LaunchProfilePreviewRequest {
            profile_id: None,
            use_system_default: true,
            workspace_name: Some(workspace.name.clone()),
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: None,
            runtime_kind: None,
        };

        let resolution = service.resolve_profile(
            &request,
            &[workspace],
            &[provider("profile-provider"), provider("workspace-provider")],
            &SharedMcpConfig::default(),
            &HashMap::new(),
        );

        assert_eq!(resolution.profile_id, None);
        assert_eq!(resolution.profile_name.as_deref(), Some("System Default"));
        assert_eq!(resolution.provider_id, None);
        assert!(!resolution.degraded);
    }

    #[test]
    fn full_preview_inherits_workspace_provider_without_a_matching_profile() {
        let service = test_service();
        let mut workspace = Workspace::new("workspace".to_string(), Some("/tmp/workspace".into()));
        workspace.provider_id = Some("workspace-provider".into());
        let request = LaunchProfilePreviewRequest {
            profile_id: None,
            use_system_default: false,
            workspace_name: Some(workspace.name.clone()),
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("claude".into()),
            runtime_kind: Some("local".into()),
        };

        let workspaces = [workspace];
        let providers = [provider("workspace-provider")];
        let resolution = service.resolve_profile(
            &request,
            &workspaces,
            &providers,
            &SharedMcpConfig::default(),
            &HashMap::new(),
        );

        assert_eq!(resolution.profile_id, None);
        assert_eq!(resolution.provider_id, None);
        assert_eq!(resolution.provider_name, None);
        assert!(!resolution.degraded);

        let projected = service
            .resolve_profile_with_provider(
                &request,
                &workspaces,
                &providers,
                None,
                &SharedMcpConfig::default(),
                &HashMap::new(),
                &CliToolRegistry::with_builtin_adapters(),
            )
            .unwrap();
        assert_eq!(projected.provider_id.as_deref(), Some("workspace-provider"));
        assert_eq!(
            projected.provider_name.as_deref(),
            Some("workspace-provider")
        );
    }

    #[test]
    fn resolve_profile_system_default_without_workspace_includes_core_skills() {
        let service = test_service();
        let request = LaunchProfilePreviewRequest {
            profile_id: None,
            use_system_default: true,
            workspace_name: None,
            project_id: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: Some("codex".into()),
            runtime_kind: None,
        };

        let resolution = service.resolve_profile(
            &request,
            &[],
            &[],
            &SharedMcpConfig::default(),
            &HashMap::new(),
        );

        assert!(resolution
            .skills
            .iter()
            .any(|skill| skill.id == "builtin:ccpanes-launch-task"));
        assert!(resolution
            .skills
            .iter()
            .any(|skill| skill.id == "builtin:ccpanes-dispatch-task"));
        assert!(resolution
            .skills
            .iter()
            .any(|skill| skill.id == "builtin:ccpanes-codex" && skill.enabled));
        assert!(resolution
            .skills
            .iter()
            .any(|skill| skill.id == "builtin:ccpanes-memory-dual-write"));
        // 默认 core 已瘦身，不再包含 workspace
        assert!(!resolution
            .skills
            .iter()
            .any(|skill| skill.id == "builtin:ccpanes-workspace"));
        assert!(!resolution.skills.is_empty());
    }

    #[test]
    fn bundled_session_prompt_names_follow_the_effective_skill_policy() {
        assert_eq!(
            LaunchProfileService::bundled_skill_names_for_session_prompt(None),
            vec![
                "launch-task",
                "dispatch-task",
                "codex",
                "dispatch-todos",
                "browse-sessions",
                "memory-dual-write",
                "mcp-guide",
                "admin",
            ]
        );

        let service = test_service();
        let mut profile = service
            .create_profile(LaunchProfileDraft {
                name: Some("Portable worker".into()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: vec!["grok".into()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                    mode: LaunchProfileSkillMode::Custom,
                    enabled_skill_ids: vec![
                        "builtin:ccpanes-dispatch-task".into(),
                        "profile:review".into(),
                    ],
                    ..Default::default()
                },
                native_overrides: Default::default(),
                is_default: false,
            })
            .unwrap();

        assert_eq!(
            LaunchProfileService::bundled_skill_names_for_session_prompt(Some(&profile)),
            vec!["dispatch-task"]
        );
        profile.skill_policy.target = "native".to_string();
        assert!(
            LaunchProfileService::bundled_skill_names_for_session_prompt(Some(&profile)).is_empty()
        );
    }

    #[test]
    fn resolve_profile_picks_default_for_requested_cli_tool() {
        let service = test_service();
        service
            .create_profile(LaunchProfileDraft {
                name: Some("Claude Default".into()),
                alias: None,
                description: None,
                provider_id: Some("claude-provider".into()),
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: vec!["claude".into()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: Default::default(),
                native_overrides: Default::default(),
                is_default: true,
            })
            .unwrap();
        service
            .create_profile(LaunchProfileDraft {
                name: Some("Codex Default".into()),
                alias: None,
                description: None,
                provider_id: Some("codex-provider".into()),
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: vec!["codex".into()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: Default::default(),
                native_overrides: Default::default(),
                is_default: true,
            })
            .unwrap();
        let providers = vec![provider("claude-provider"), provider("codex-provider")];

        let codex_resolution = service.resolve_profile(
            &LaunchProfilePreviewRequest {
                profile_id: None,
                use_system_default: false,
                workspace_name: None,
                project_id: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                provider_selection: LaunchProviderSelection::Inherit,
                cli_tool: Some("codex".into()),
                runtime_kind: None,
            },
            &[],
            &providers,
            &SharedMcpConfig::default(),
            &HashMap::new(),
        );
        let claude_resolution = service.resolve_profile(
            &LaunchProfilePreviewRequest {
                profile_id: None,
                use_system_default: false,
                workspace_name: None,
                project_id: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                provider_selection: LaunchProviderSelection::Inherit,
                cli_tool: Some("claude".into()),
                runtime_kind: None,
            },
            &[],
            &providers,
            &SharedMcpConfig::default(),
            &HashMap::new(),
        );

        assert_eq!(
            codex_resolution.profile_name.as_deref(),
            Some("Codex Default")
        );
        assert_eq!(
            claude_resolution.profile_name.as_deref(),
            Some("Claude Default")
        );
        assert_eq!(
            service
                .list_profiles()
                .iter()
                .filter(|profile| profile.is_default)
                .count(),
            2
        );
    }

    #[test]
    fn migration_drops_runtime_and_keeps_one_default_per_cli() {
        // 旧数据：同一个 codex 按运行位置各存了一份默认，外加一份不限运行位置的普通配置
        let raw = |name: &str, runtime: Option<&str>, is_default: bool| LaunchProfile {
            id: name.to_string(),
            name: name.to_string(),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: Default::default(),
            target_tools: vec!["codex".into()],
            target_runtime: runtime.map(str::to_string),
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            is_default,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let mut config = LaunchProfileConfig {
            profiles: vec![
                raw("wsl-default", Some("wsl"), true),
                raw("local-default", Some("local"), true),
                raw("plain", None, false),
            ],
            ..Default::default()
        };

        assert!(LaunchProfileService::migrate_to_runtime_agnostic(
            &mut config
        ));
        assert!(config
            .profiles
            .iter()
            .all(|profile| profile.target_runtime.is_none()));
        let defaults: Vec<&str> = config
            .profiles
            .iter()
            .filter(|profile| profile.is_default)
            .map(|profile| profile.id.as_str())
            .collect();
        // 本机那份优先于 WSL 那份
        assert_eq!(defaults, vec!["local-default"]);
        // 幂等：再跑一遍无改动
        assert!(!LaunchProfileService::migrate_to_runtime_agnostic(
            &mut config
        ));
    }

    #[test]
    fn saved_profiles_never_carry_a_runtime() {
        let service = test_service();
        let profile = mk_profile(
            &service,
            "Codex Local",
            &["codex"],
            Some("wsl"),
            false,
            false,
        );
        assert!(profile.target_runtime.is_none());
    }

    #[test]
    fn resolve_profile_ignores_workspace_profile_when_cli_tool_does_not_match() {
        let service = test_service();
        let claude_profile = service
            .create_profile(LaunchProfileDraft {
                name: Some("Claude Workspace".into()),
                alias: None,
                description: None,
                provider_id: Some("claude-provider".into()),
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: vec!["claude".into()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: Default::default(),
                native_overrides: Default::default(),
                is_default: false,
            })
            .unwrap();
        service
            .create_profile(LaunchProfileDraft {
                name: Some("Codex Default".into()),
                alias: None,
                description: None,
                provider_id: Some("codex-provider".into()),
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: vec!["codex".into()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: Default::default(),
                native_overrides: Default::default(),
                is_default: true,
            })
            .unwrap();
        let workspace = workspace(&claude_profile.id);

        let resolution = service.resolve_profile(
            &LaunchProfilePreviewRequest {
                profile_id: None,
                use_system_default: false,
                workspace_name: Some(workspace.name.clone()),
                project_id: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                provider_selection: LaunchProviderSelection::Inherit,
                cli_tool: Some("codex".into()),
                runtime_kind: None,
            },
            &[workspace],
            &[provider("claude-provider"), provider("codex-provider")],
            &SharedMcpConfig::default(),
            &HashMap::new(),
        );

        assert_eq!(resolution.provider_id, None);
        assert!(resolution.degraded);
        assert!(resolution
            .warnings
            .iter()
            .any(|warning| warning.contains("not compatible with codex")));
    }

    #[test]
    fn disabled_mcp_policy_does_not_resolve_or_inject_shared_mcp() {
        let service = test_service();
        let profile = service
            .create_profile(LaunchProfileDraft {
                name: Some("No MCP".into()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: vec!["codex".into()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: crate::models::launch_profile::LaunchProfileMcpPolicy {
                    mode: LaunchProfileMcpMode::Disabled,
                    ..Default::default()
                },
                skill_policy: Default::default(),
                native_overrides: Default::default(),
                is_default: false,
            })
            .unwrap();
        let shared_config = shared_mcp_config();
        let running = HashMap::from([(
            "context7".to_string(),
            "http://127.0.0.1:3100/mcp".to_string(),
        )]);

        let resolution = service.resolve_profile(
            &LaunchProfilePreviewRequest {
                profile_id: Some(profile.id.clone()),
                use_system_default: false,
                workspace_name: None,
                project_id: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                provider_selection: LaunchProviderSelection::Inherit,
                cli_tool: Some("codex".into()),
                runtime_kind: None,
            },
            &[],
            &[],
            &shared_config,
            &running,
        );
        let injected = service.resolve_shared_mcp_urls_for_profile(
            Some(&profile.id),
            None,
            Some("codex"),
            None,
            running,
        );

        assert!(resolution.mcp_servers.is_empty());
        assert!(injected.is_empty());
    }

    #[test]
    fn core_skill_policy_respects_disabled_builtin_ids() {
        let service = test_service();
        let profile = service
            .create_profile(LaunchProfileDraft {
                name: Some("Core minus one".into()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: vec!["codex".into()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                    mode: LaunchProfileSkillMode::Core,
                    disabled_skill_ids: vec!["builtin:ccpanes-launch-task".into()],
                    ..Default::default()
                },
                native_overrides: Default::default(),
                is_default: false,
            })
            .unwrap();

        let resolution = service.resolve_profile(
            &LaunchProfilePreviewRequest {
                profile_id: Some(profile.id),
                use_system_default: false,
                workspace_name: None,
                project_id: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                provider_selection: LaunchProviderSelection::Inherit,
                cli_tool: Some("codex".into()),
                runtime_kind: None,
            },
            &[],
            &[],
            &SharedMcpConfig::default(),
            &HashMap::new(),
        );

        assert!(!resolution
            .skills
            .iter()
            .any(|skill| skill.id == "builtin:ccpanes-launch-task"));
        // workspace 已移出默认 core，断言为不存在
        assert!(!resolution
            .skills
            .iter()
            .any(|skill| skill.id == "builtin:ccpanes-workspace"));
        // 其他默认 core skill 仍然存在
        assert!(resolution
            .skills
            .iter()
            .any(|skill| skill.id == "builtin:ccpanes-memory-dual-write"));
    }

    #[test]
    fn profile_skill_policy_resolves_and_builds_session_prompt() {
        let service = test_service();
        let profile = service
            .create_profile(LaunchProfileDraft {
                name: Some("Profile Skill".into()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: vec!["codex".into()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                    mode: LaunchProfileSkillMode::Custom,
                    enabled_skill_ids: vec!["profile:review-guard".into()],
                    profile_skills: vec![crate::models::launch_profile::LaunchProfileSkill {
                        id: "review-guard".into(),
                        name: "Review Guard".into(),
                        description: Some("Check risky changes first".into()),
                        content: "Prioritize regressions and missing tests.".into(),
                    }],
                    ..Default::default()
                },
                native_overrides: Default::default(),
                is_default: false,
            })
            .unwrap();

        let resolution = service.resolve_profile(
            &LaunchProfilePreviewRequest {
                profile_id: Some(profile.id.clone()),
                use_system_default: false,
                workspace_name: None,
                project_id: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                provider_selection: LaunchProviderSelection::Inherit,
                cli_tool: Some("codex".into()),
                runtime_kind: None,
            },
            &[],
            &[],
            &SharedMcpConfig::default(),
            &HashMap::new(),
        );
        let prompt = service
            .session_skill_prompt_for_profile(Some(&profile))
            .expect("profile skill prompt");

        assert!(resolution.skills.iter().any(|skill| {
            skill.id == "profile:review-guard" && skill.source == "profile" && skill.enabled
        }));
        assert!(prompt.contains("<ccpanes-launch-profile-skills>"));
        assert!(prompt.contains("Review Guard"));
        assert!(prompt.contains("Prioritize regressions and missing tests."));
    }

    #[test]
    fn selected_user_skill_resolves_and_injects_session_prompt() {
        let service = test_service();
        let user_skill_service = UserSkillService::new(service.user_skills_dir.clone());
        user_skill_service
            .write_skill(
                &crate::services::InstalledUserSkill {
                    id: "frontend-design".into(),
                    name: "frontend-design".into(),
                    description: Some("Improve frontend hierarchy".into()),
                    category: Some("design-visual".into()),
                    tags: vec!["design".into()],
                    version: "1.0.0".into(),
                    license: Some("MIT".into()),
                    homepage_url: None,
                    source_url: Some("https://example.com/frontend-design.md".into()),
                    content_sha256: "sha".into(),
                    installed_at: "2026-05-12T00:00:00Z".into(),
                    file_path: None,
                    provenance: None,
                    gone: false,
                },
                "Use layout, spacing, and typography deliberately.",
            )
            .unwrap();

        let profile = service
            .create_profile(LaunchProfileDraft {
                name: Some("Design Skills".into()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: vec!["codex".into()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                    mode: LaunchProfileSkillMode::Custom,
                    enabled_skill_ids: vec!["user:frontend-design".into()],
                    ..Default::default()
                },
                native_overrides: Default::default(),
                is_default: false,
            })
            .unwrap();

        let resolution = service.resolve_profile(
            &LaunchProfilePreviewRequest {
                profile_id: Some(profile.id.clone()),
                use_system_default: false,
                workspace_name: None,
                project_id: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                provider_selection: LaunchProviderSelection::Inherit,
                cli_tool: Some("codex".into()),
                runtime_kind: None,
            },
            &[],
            &[],
            &SharedMcpConfig::default(),
            &HashMap::new(),
        );
        let prompt = service
            .session_skill_prompt_for_profile(Some(&profile))
            .expect("user skill prompt");

        assert!(resolution.skills.iter().any(|skill| {
            skill.id == "user:frontend-design" && skill.source == "user" && skill.enabled
        }));
        assert!(prompt.contains("frontend-design"));
        assert!(prompt.contains("Use layout, spacing, and typography deliberately."));
    }

    #[test]
    fn include_external_claude_skills_false_excludes_claude_skills() {
        let temp = tempfile::tempdir().unwrap();
        let claude_root = temp.path().join("claude").join("skills");
        write_external_skill(
            &claude_root,
            "rust-patterns",
            "---\nname: Rust Patterns\n---\nUse Rust.",
        );
        // 没有启动档开关的来源（pi）只在资源库里列出，不进启动档的解析结果
        let pi_root = temp.path().join("pi").join("skills");
        write_external_skill(&pi_root, "pi-only", "# Pi only");
        let service = test_service_with_external_roots(
            vec![
                ("claude".to_string(), claude_root),
                ("pi".to_string(), pi_root),
            ],
            Some(temp.path().join("plugins")),
        );
        let profile = service
            .create_profile(LaunchProfileDraft {
                name: Some("No Claude Skills".into()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: vec!["claude".into()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                    include_external_claude_skills: false,
                    ..Default::default()
                },
                native_overrides: Default::default(),
                is_default: false,
            })
            .unwrap();

        let resolution = service.resolve_profile(
            &LaunchProfilePreviewRequest {
                profile_id: Some(profile.id),
                use_system_default: false,
                workspace_name: None,
                project_id: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                provider_selection: LaunchProviderSelection::Inherit,
                cli_tool: Some("claude".into()),
                runtime_kind: None,
            },
            &[],
            &[],
            &SharedMcpConfig::default(),
            &HashMap::new(),
        );

        assert!(!resolution
            .skills
            .iter()
            .any(|skill| skill.source.starts_with("external_")));
    }

    #[test]
    fn custom_policy_only_resolves_selected_external_skill() {
        let temp = tempfile::tempdir().unwrap();
        let claude_root = temp.path().join("claude").join("skills");
        write_external_skill(&claude_root, "rust-patterns", "# Rust Patterns");
        write_external_skill(&claude_root, "frontend-ui", "# Frontend UI");
        let service = test_service_with_external_roots(
            vec![("claude".to_string(), claude_root)],
            Some(temp.path().join("plugins")),
        );
        let profile = service
            .create_profile(LaunchProfileDraft {
                name: Some("Selected External".into()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: vec!["claude".into()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                    mode: LaunchProfileSkillMode::Custom,
                    enabled_skill_ids: vec!["claude:rust-patterns".into()],
                    ..Default::default()
                },
                native_overrides: Default::default(),
                is_default: false,
            })
            .unwrap();

        let resolution = service.resolve_profile(
            &LaunchProfilePreviewRequest {
                profile_id: Some(profile.id),
                use_system_default: false,
                workspace_name: None,
                project_id: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                provider_selection: LaunchProviderSelection::Inherit,
                cli_tool: Some("claude".into()),
                runtime_kind: None,
            },
            &[],
            &[],
            &SharedMcpConfig::default(),
            &HashMap::new(),
        );

        assert!(resolution
            .skills
            .iter()
            .any(|skill| skill.id == "claude:rust-patterns"));
        assert!(!resolution
            .skills
            .iter()
            .any(|skill| skill.id == "claude:frontend-ui"));
    }

    #[test]
    fn disabled_external_skill_id_is_excluded_in_core_mode() {
        let temp = tempfile::tempdir().unwrap();
        let claude_root = temp.path().join("claude").join("skills");
        write_external_skill(&claude_root, "rust-patterns", "# Rust Patterns");
        write_external_skill(&claude_root, "frontend-ui", "# Frontend UI");
        let service = test_service_with_external_roots(
            vec![("claude".to_string(), claude_root)],
            Some(temp.path().join("plugins")),
        );
        let profile = service
            .create_profile(LaunchProfileDraft {
                name: Some("Disable One External".into()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: vec!["claude".into()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                    disabled_skill_ids: vec!["claude:frontend-ui".into()],
                    ..Default::default()
                },
                native_overrides: Default::default(),
                is_default: false,
            })
            .unwrap();

        let resolution = service.resolve_profile(
            &LaunchProfilePreviewRequest {
                profile_id: Some(profile.id),
                use_system_default: false,
                workspace_name: None,
                project_id: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                provider_selection: LaunchProviderSelection::Inherit,
                cli_tool: Some("claude".into()),
                runtime_kind: None,
            },
            &[],
            &[],
            &SharedMcpConfig::default(),
            &HashMap::new(),
        );

        assert!(resolution
            .skills
            .iter()
            .any(|skill| skill.id == "claude:rust-patterns"));
        assert!(!resolution
            .skills
            .iter()
            .any(|skill| skill.id == "claude:frontend-ui"));
    }

    #[test]
    fn custom_external_skill_prompt_appends_allowed_skills() {
        let temp = tempfile::tempdir().unwrap();
        let claude_root = temp.path().join("claude").join("skills");
        write_external_skill(
            &claude_root,
            "rust-patterns",
            "---\nname: Idiomatic Rust\ndescription: Prefer type-safe Rust\n---\nFull content is not embedded.",
        );
        let service = test_service_with_external_roots(
            vec![("claude".to_string(), claude_root)],
            Some(temp.path().join("plugins")),
        );
        let profile = service
            .create_profile(LaunchProfileDraft {
                name: Some("Allowed External".into()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: Default::default(),
                target_tools: vec!["claude".into()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: Default::default(),
                skill_policy: crate::models::launch_profile::LaunchProfileSkillPolicy {
                    mode: LaunchProfileSkillMode::Custom,
                    enabled_skill_ids: vec!["claude:rust-patterns".into()],
                    ..Default::default()
                },
                native_overrides: Default::default(),
                is_default: false,
            })
            .unwrap();

        let prompt = service
            .session_skill_prompt_for_profile(Some(&profile))
            .expect("allowed skills prompt");

        assert!(prompt.contains("<allowed-skills>"));
        assert!(prompt.contains("- Idiomatic Rust (Prefer type-safe Rust)"));
        assert!(!prompt.contains("Full content is not embedded."));
    }
}
