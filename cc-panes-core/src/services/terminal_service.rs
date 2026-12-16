use crate::constants::events as EV;
use crate::events::{EventEmitter, SessionNotifier, TurnSignal};
use crate::models::shared_mcp::SharedMcpConfig;
use crate::models::{
    CliTool, CreateSessionRequest, JobMemoryWarning, LaunchProfile, LaunchProfileMcpMode,
    LaunchProfileSkillMode, LaunchProviderSelection, McpDelivery, PolicyOutcome,
    ResourcePolicyStatus, SessionResourcePolicy, SshConnectionInfo, StoreCheckpointOutcome,
    TerminalBufferMode, TerminalCheckpoint, TerminalDeltaResize, TerminalExit, TerminalGeometry,
    TerminalOutput, TerminalOutputFlowStat, TerminalRecoverySnapshot, TerminalReplaySnapshot,
    WslLaunchInfo,
};
use crate::pty::{spawn_pty, PtyConfig, PtyProcess, ReaderIoWatch};
use crate::services::pi_rpc_service::PiManagedStateCleanup;
use crate::services::{
    adapt_plan_for_runtime, managed_provider_conflict_env_keys, resolve_provider_plan,
    validate_provider_runtime, CreateSessionOutcome, DefaultSkillService, LaunchProfileService,
    PiRpcLaunchSpec, ProjectCliHooksService, ProviderLaunchEnv, ProviderMode,
    ProviderResolutionInput, ProviderService, ResolvedProviderPlan, SettingsService, SpecService,
    SshConnectionService, SshCredentialService, TerminalLinkContext, WorkspaceService,
};
use crate::utils::error::{AppError, AppResult};
use crate::utils::{orchestrator_manifest, validate_launch_cwd, AppPaths, LaunchRuntime};
use anyhow::{anyhow, Result};
use cc_cli_adapters::launch_args::{self, LaunchArgsInput, LaunchOption};
use cc_cli_adapters::{
    CliAdapterContext, CliProvider, CliToolAdapter, CliToolRegistry, PiAdapterOptions, PiTransport,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
#[cfg(test)]
use std::thread;
use std::time::{Duration, Instant};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

mod agent_chat_launch;
pub use agent_chat_launch::{codex_config_overrides_to_json, AgentChatLaunchOverlay};
mod csi_mode_detect;
mod cursor_chat_capture;
mod freehand_session_capture;
mod hooks_sync;
mod launch_threads;
mod osc_resume_capture;
mod osc_state_detect;
mod output_archive;
mod output_batch_clock;
mod plain_output;
mod redact_gateway_launch;
#[cfg(test)]
mod runtime_regression_tests;
use plain_output::OutputBuffer;
mod shell_integration;
mod which_cache;
#[cfg(windows)]
mod windows_codex;
mod wsl_codex;
#[cfg(test)]
pub(crate) use wsl_codex::native_cli_install_hint;
mod wsl_mcp_proxy;
#[cfg(any(windows, test))]
mod wsl_opencode;

use self::which_cache::cached_which;
use self::wsl_codex::{strip_wsl_proxy_env_vars, WslManagedPiStateCleanup, WSL_PROXY_ENV_KEYS};
use super::ssh_terminal_service::{spawn_ssh_terminal, SshTerminalConfig};
use super::terminal_output_flow::{
    OutputFlowDiagnostics, OutputFlowGate, ParkOutcome, FAILSAFE_TIMEOUTS_BEFORE_DESYNC,
    PRODUCER_PAUSE_FAILSAFE,
};

/// SSH 启动链没有接上的选项：参数本身多半能传，但续接 id、模型、提示词这些此前一直不经 SSH
/// 下发。请求了就记日志，不静默忽略（docs/124 约定 2）。
const SSH_UNFORWARDED_OPTIONS: &[LaunchOption] = &[
    LaunchOption::Resume,
    LaunchOption::Fork,
    LaunchOption::Prompt,
    LaunchOption::SystemPrompt,
    LaunchOption::Model,
    LaunchOption::Effort,
    LaunchOption::Verbose,
    LaunchOption::MaxTurns,
    LaunchOption::ExtraArgs,
    LaunchOption::ScreenMode,
    LaunchOption::ReadOnly,
    LaunchOption::Headless,
    LaunchOption::NativeSettings,
];

/// 供会话历史在恢复 Codex 前复用现有 rollout 预检，不改变捕获链行为。
pub fn codex_rollout_exists(session_id: &str, distro: Option<&str>) -> Option<bool> {
    osc_resume_capture::codex_rollout_exists(session_id, distro)
}

/// 同上，本地检查时把各登录账号的 `CODEX_HOME` 也算进去。
pub fn codex_rollout_exists_in(
    session_id: &str,
    distro: Option<&str>,
    extra_codex_homes: &[PathBuf],
) -> Option<bool> {
    osc_resume_capture::codex_rollout_exists_in(session_id, distro, extra_codex_homes)
}

/// 把解析结果交给适配器：密钥、接口地址、登录目录都来自统一入口
/// （`ProviderService::resolve_launch_env`）已经按账号和目标 CLI 解析好的值，
/// 适配器不再自己从供应商上取。
fn to_cli_provider(
    provider: crate::models::provider::Provider,
    launch_env: &ProviderLaunchEnv,
) -> CliProvider {
    CliProvider {
        id: provider.id,
        name: provider.name,
        provider_type: serde_json::to_value(provider.provider_type)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_else(|| "unknown".to_string()),
        api_key: launch_env.api_key.clone(),
        base_url: launch_env.base_url.clone(),
        region: provider.region,
        project_id: provider.project_id,
        aws_profile: provider.aws_profile,
        config_dir: launch_env.config_dir.clone(),
        codex_wire_api: launch_env.codex_wire_api.clone(),
        is_default: provider.is_default,
        disable_telemetry: launch_env.telemetry_opt_out,
    }
}

fn create_session_outcome(
    session_id: String,
    reused_existing: bool,
    provider_plan: &ResolvedProviderPlan,
) -> CreateSessionOutcome {
    CreateSessionOutcome {
        session_id,
        reused_existing,
        resolved_model_id: provider_plan.model_id.clone(),
        resolved_account_id: provider_plan.account_id.clone(),
        resolved_provider_id: provider_plan
            .provider
            .as_ref()
            .map(|provider| provider.id.clone()),
    }
}

fn merge_session_prompts(parts: impl IntoIterator<Item = Option<String>>) -> Option<String> {
    let merged = parts
        .into_iter()
        .flatten()
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if merged.is_empty() {
        None
    } else {
        Some(merged)
    }
}

/// 内置可移植技能 / 工作空间技能是否以会话提示词送达（docs/110 批 1）：adapter **实际没消费**
/// 挂载路径（本机 `skills.mount == None`，或该运行时不经 adapter）且有提示词通道时才回退。
/// 判据读注入描述，不再看投递模式里有没有 Native*；消费了挂载还回退会让同一技能出现两遍。
fn uses_portable_skill_session_prompt_fallback(
    registry: &CliToolRegistry,
    cli_tool: CliTool,
    runtime_kind: &str,
) -> bool {
    registry.get(cli_tool.as_id()).is_some_and(|adapter| {
        adapter
            .injection_profile()
            .uses_skill_prompt_fallback(runtime_kind)
    })
}

fn launch_cancelled_error(launch_id: Option<&str>, stage: &str) -> AppError {
    let mut params = HashMap::from([("stage".to_string(), stage.to_string())]);
    if let Some(launch_id) = launch_id {
        params.insert("launchId".to_string(), launch_id.to_string());
    }
    AppError::coded_with_params(
        "LAUNCH_CANCELLED",
        format!("Terminal launch was cancelled during {stage}"),
        params,
    )
}

fn log_launch_stage(
    launch_id: Option<&str>,
    session_id: Option<&str>,
    cli_tool: CliTool,
    runtime_kind: &str,
    started_at: Instant,
    stage: &str,
    outcome: &str,
) {
    info!(
        launch_id = launch_id.unwrap_or("<none>"),
        session_id = session_id.unwrap_or("<pending>"),
        cli_tool = cli_tool.as_id(),
        runtime_kind,
        stage,
        elapsed_ms = started_at.elapsed().as_millis() as u64,
        outcome,
        "terminal launch stage"
    );
}

/// 允许写项目级 MCP 文件的已登记根（docs/110）：本次的项目路径 + 所属工作空间的根目录与其中
/// 未归档的项目。默认工作空间的 path 是数据目录本身，不算项目根。
fn registered_mcp_roots(
    project_path: &str,
    workspace: Option<&crate::models::Workspace>,
    data_dir: &Path,
) -> Vec<String> {
    let mut roots = vec![project_path.trim().to_string()];
    if let Some(workspace) = workspace {
        if let Some(path) = workspace
            .path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty() && !Path::new(path).starts_with(data_dir))
        {
            roots.push(path.to_string());
        }
        roots.extend(
            workspace
                .projects
                .iter()
                .filter(|project| project.archived_at.is_none())
                .map(|project| project.path.trim().to_string()),
        );
    }
    roots.retain(|root| !root.is_empty());
    roots.dedup();
    roots
}

/// 本次会话是否挂载 CC-Panes 内置 skill。
///
/// 内置 skill 物化在 `<data_dir>/skills/builtin`，按会话经 CLI 参数挂载
/// （Claude `--plugin-dir` / Codex 项目 `.agents/skills` 链接），**不写用户的 CLI Home**。
/// `LaunchProfileSkillMode::Disabled` 时返回空——此时 adapter 完全不碰 skill 配置。
///
/// 内置技能按单个生效：没选全部时挂 `builtin-sets/<hash>/` 子集，一个都没选则不挂
/// （`builtin_skill_sets::builtin_mount_dir`）。
fn skill_mount_paths_for_profile(
    profile: Option<&LaunchProfile>,
    builtin_skills_dir: &std::path::Path,
    workspace_skills_root: Option<&std::path::Path>,
) -> Vec<String> {
    let disabled = profile
        .map(|profile| profile.skill_policy.mode == LaunchProfileSkillMode::Disabled)
        .unwrap_or(false);
    if disabled {
        return Vec::new();
    }
    let mut paths = Vec::new();
    let selection = LaunchProfileService::builtin_skill_selection(profile);
    if let Some(dir) =
        crate::services::builtin_skill_sets::builtin_mount_dir(builtin_skills_dir, &selection)
    {
        paths.push(dir.to_string_lossy().into_owned());
    }
    // Workspace skills ride the same per-session mount; the profile can opt out.
    let include_workspace = profile
        .map(|profile| profile.skill_policy.include_workspace_skills)
        .unwrap_or(true);
    if include_workspace {
        if let Some(root) = workspace_skills_root.filter(|root| root.is_dir()) {
            paths.push(root.to_string_lossy().into_owned());
        }
    }
    paths
}

/// Inline workspace skills for launches whose adapter does not consume the skill mounts but
/// has a session-prompt channel (`InjectionProfile::uses_skill_prompt_fallback`; after docs/110
/// 批 1 that is only non-adapter runtimes such as Grok over WSL). Mount-consuming launches must
/// not get this — they would see every skill twice.
fn workspace_skill_session_prompt(
    profile: Option<&LaunchProfile>,
    skills: &[crate::services::ProjectSkillContent],
) -> Option<String> {
    let disabled = profile
        .map(|profile| profile.skill_policy.mode == LaunchProfileSkillMode::Disabled)
        .unwrap_or(false);
    let include_workspace = profile
        .map(|profile| profile.skill_policy.include_workspace_skills)
        .unwrap_or(true);
    if disabled || !include_workspace || skills.is_empty() {
        return None;
    }
    let mut prompt = String::from(
        "<ccpanes-workspace-skills>\n\
         These skills belong to the current CC-Panes workspace. Follow them when they are \
         relevant to the user's request.\n",
    );
    for skill in skills {
        prompt.push_str("\n## ");
        prompt.push_str(&skill.skill.name);
        prompt.push('\n');
        if let Some(description) = skill
            .skill
            .description
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            prompt.push_str(description);
            prompt.push_str("\n\n");
        }
        prompt.push_str("Skill directory: ");
        prompt.push_str(&skill.skill.dir_path);
        prompt.push_str("\n\n");
        prompt.push_str(skill.content.trim());
        prompt.push('\n');
    }
    prompt.push_str("</ccpanes-workspace-skills>");
    Some(prompt)
}

/// 本次启动是否把共享 MCP 收成一条 `ccpanes-hub`（docs/113）。启动档选了 hub 投递、MCP 没全关，
/// 且 CLI 描述声明能用 hub、运行时是本机（`InjectionProfile::hub_delivery_supported`）；
/// 任一不满足就回退直连——与前端 `hubDeliverySupported` 同口径。
fn launch_uses_mcp_hub(
    profile: Option<&LaunchProfile>,
    injection_profile: &cc_cli_adapters::InjectionProfile,
    runtime_kind: &str,
) -> bool {
    profile.is_some_and(|profile| {
        profile.mcp_policy.delivery == McpDelivery::Hub
            && profile.mcp_policy.mode != LaunchProfileMcpMode::Disabled
    }) && injection_profile.hub_delivery_supported(runtime_kind)
}

fn launch_profile_isolates_mcp(profile: Option<&LaunchProfile>) -> bool {
    profile
        .map(|profile| match profile.mcp_policy.mode {
            LaunchProfileMcpMode::Disabled | LaunchProfileMcpMode::Custom => true,
            LaunchProfileMcpMode::Default => {
                !profile.mcp_policy.enabled_server_ids.is_empty()
                    || !profile.mcp_policy.disabled_server_ids.is_empty()
                    || !profile.mcp_policy.include_ccpanes_mcp
                    || !profile.mcp_policy.include_shared_mcp
            }
        })
        .unwrap_or(false)
}

/// 共享 MCP 服务器的原始 stdio 定义（Claude 条目形状，docs/104）。
/// 只认 stdio 的 CLI（jcode）用它绕过 HTTP 桥直接注入源命令；只收本次实际
/// 暴露（出现在 URL 表）的服务器。HTTP 原生型共享服务器没有 stdio 源，不在表中。
/// 这个 CLI 能不能连上这条远程 MCP：transport / 请求头 / 运行时规则全部来自 adapter 的
/// 注入描述（`InjectionProfile::remote_mcp_supported`，docs/110 批 0）。前端读同一份描述置灰。
fn remote_mcp_supported(
    remote: &crate::models::shared_mcp::SharedMcpRemote,
    profile: &cc_cli_adapters::InjectionProfile,
    runtime_kind: &str,
) -> bool {
    profile.remote_mcp_supported(&remote.transport, !remote.headers.is_empty(), runtime_kind)
}

fn retain_supported_remote_mcp(
    mut urls: HashMap<String, String>,
    shared_mcp_config: &SharedMcpConfig,
    profile: &cc_cli_adapters::InjectionProfile,
    runtime_kind: &str,
) -> HashMap<String, String> {
    urls.retain(|name, _| {
        shared_mcp_config
            .servers
            .get(name)
            .and_then(|server| server.remote.as_ref())
            .is_none_or(|remote| remote_mcp_supported(remote, profile, runtime_kind))
    });
    urls
}

fn shared_mcp_remote_specs(
    urls: &HashMap<String, String>,
    shared_mcp_config: &SharedMcpConfig,
) -> std::collections::BTreeMap<String, cc_cli_adapters::RemoteMcpSpec> {
    urls.keys()
        .filter_map(|name| {
            let remote = shared_mcp_config.servers.get(name)?.remote.as_ref()?;
            Some((
                name.clone(),
                cc_cli_adapters::RemoteMcpSpec {
                    transport: remote.transport.clone(),
                    headers: remote
                        .headers
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect(),
                },
            ))
        })
        .collect()
}

fn shared_mcp_stdio_specs(
    urls: &HashMap<String, String>,
    shared_mcp_config: &SharedMcpConfig,
) -> std::collections::BTreeMap<String, serde_json::Value> {
    urls.keys()
        .filter_map(|name| {
            let server = shared_mcp_config.servers.get(name)?;
            if server.remote.is_some() {
                return None;
            }
            Some((
                name.clone(),
                serde_json::json!({
                    "command": server.command,
                    "args": server.args,
                    "env": server.env,
                }),
            ))
        })
        .collect()
}

/// Server names this launch may keep. `workspace_mcp_server_names` (workspace layer +
/// project overlay, docs/98) follow the same enabled/disabled id rules as shared servers:
/// Default mode keeps all but `disabled_server_ids`, Custom keeps only `enabled_server_ids`.
fn allowed_mcp_server_ids_for_profile(
    profile: Option<&LaunchProfile>,
    shared_mcp_config: &SharedMcpConfig,
    workspace_mcp_server_names: &[String],
) -> Vec<String> {
    let Some(profile) = profile else {
        return Vec::new();
    };
    if profile.mcp_policy.mode == LaunchProfileMcpMode::Disabled {
        return Vec::new();
    }

    let mut allowed = HashSet::new();
    if profile.mcp_policy.include_ccpanes_mcp {
        allowed.insert("ccpanes".to_string());
    }

    if profile.mcp_policy.mode == LaunchProfileMcpMode::Default {
        let disabled = profile
            .mcp_policy
            .disabled_server_ids
            .iter()
            .map(String::as_str)
            .collect::<HashSet<_>>();
        allowed.extend(
            workspace_mcp_server_names
                .iter()
                .filter(|name| !disabled.contains(name.as_str()))
                .cloned(),
        );
    } else {
        // Custom: explicit opt-in by name, independent of the shared-MCP switch.
        allowed.extend(
            profile
                .mcp_policy
                .enabled_server_ids
                .iter()
                .filter(|id| workspace_mcp_server_names.contains(id))
                .cloned(),
        );
    }

    if profile.mcp_policy.include_shared_mcp {
        match profile.mcp_policy.mode {
            LaunchProfileMcpMode::Custom => {
                allowed.extend(profile.mcp_policy.enabled_server_ids.iter().cloned());
            }
            LaunchProfileMcpMode::Default => {
                let disabled = profile
                    .mcp_policy
                    .disabled_server_ids
                    .iter()
                    .map(String::as_str)
                    .collect::<HashSet<_>>();
                allowed.extend(
                    shared_mcp_config
                        .servers
                        .keys()
                        .filter(|name| !disabled.contains(name.as_str()))
                        .cloned(),
                );
                allowed.extend(profile.mcp_policy.enabled_server_ids.iter().cloned());
            }
            LaunchProfileMcpMode::Disabled => {}
        }
    }

    let mut allowed = allowed.into_iter().collect::<Vec<_>>();
    allowed.sort();
    allowed
}

fn selected_shared_mcp_config_toml_for_codex(
    allowed_mcp_server_ids: &[String],
    shared_mcp_config: &SharedMcpConfig,
) -> String {
    let allowed = allowed_mcp_server_ids
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    let mut servers = toml::map::Map::new();

    for (name, config) in &shared_mcp_config.servers {
        if !allowed.contains(name.as_str()) || config.remote.is_some() {
            continue;
        }

        let mut server = toml::map::Map::new();
        server.insert(
            "command".to_string(),
            toml::Value::String(config.command.clone()),
        );
        server.insert(
            "args".to_string(),
            toml::Value::Array(
                config
                    .args
                    .iter()
                    .cloned()
                    .map(toml::Value::String)
                    .collect(),
            ),
        );
        if !config.env.is_empty() {
            let env = config
                .env
                .iter()
                .map(|(key, value)| (key.clone(), toml::Value::String(value.clone())))
                .collect::<toml::map::Map<_, _>>();
            server.insert("env".to_string(), toml::Value::Table(env));
        }
        servers.insert(name.clone(), toml::Value::Table(server));
    }

    if servers.is_empty() {
        return String::new();
    }

    let mut root = toml::map::Map::new();
    root.insert("mcp_servers".to_string(), toml::Value::Table(servers));
    toml::to_string_pretty(&toml::Value::Table(root)).unwrap_or_default()
}

/// 进程级 which 结果缓存，避免每次调用遍历 PATH（macOS 含网络路径时可能阻塞 3-10 秒）
/// 解析默认 Shell
/// Windows: 优先 pwsh > powershell > cmd
/// Unix: 使用 $SHELL 或 /bin/sh
fn resolve_default_shell() -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        // 优先 PowerShell 7
        if cached_which("pwsh").is_ok() {
            return ("pwsh".to_string(), vec![]);
        }
        // PowerShell 5.1
        if cached_which("powershell").is_ok() {
            return ("powershell".to_string(), vec![]);
        }
        // cmd.exe
        let comspec = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".to_string());
        (comspec, vec![])
    }
    #[cfg(unix)]
    {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
        (shell, vec![])
    }
}

/// Shell 信息
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellInfo {
    pub id: String,
    pub name: String,
    pub path: String,
}

impl ShellInfo {
    fn new(id: &str, name: &str, path: &str) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            path: path.to_string(),
        }
    }
}

/// 探测系统可用 Shell
pub fn detect_shells() -> Vec<ShellInfo> {
    let mut shells = vec![];

    #[cfg(windows)]
    {
        // 1. PowerShell 7
        if let Ok(path) = cached_which("pwsh") {
            shells.push(ShellInfo::new(
                "pwsh",
                "PowerShell 7",
                &path.to_string_lossy(),
            ));
        }
        // 2. PowerShell 5.1
        if let Ok(path) = cached_which("powershell") {
            shells.push(ShellInfo::new(
                "powershell",
                "Windows PowerShell",
                &path.to_string_lossy(),
            ));
        }
        // 3. cmd.exe
        let comspec = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".to_string());
        shells.push(ShellInfo::new("cmd", "Command Prompt", &comspec));
        // 4. Git Bash
        let git_bash = "C:\\Program Files\\Git\\bin\\bash.exe";
        if std::path::Path::new(git_bash).exists() {
            shells.push(ShellInfo::new("git-bash", "Git Bash", git_bash));
        }
        // 5. WSL
        if cached_which("wsl").is_ok() {
            shells.push(ShellInfo::new("wsl", "WSL", "wsl"));
        }
    }

    #[cfg(unix)]
    {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
        let name = std::path::Path::new(&shell)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "sh".to_string());
        shells.push(ShellInfo::new(&name, &name, &shell));

        // 常见 shells
        for (id, name, path) in &[
            ("bash", "Bash", "/bin/bash"),
            ("zsh", "Zsh", "/bin/zsh"),
            ("fish", "Fish", "/usr/bin/fish"),
        ] {
            if std::path::Path::new(path).exists() && !shells.iter().any(|s| s.id == *id) {
                shells.push(ShellInfo::new(id, name, path));
            }
        }
    }

    shells
}

/// 根据 shell ID 解析 Shell 路径
fn resolve_shell(shell_id: Option<&str>) -> (String, Vec<String>) {
    if let Some(id) = shell_id {
        let shells = detect_shells();
        if let Some(shell) = shells.iter().find(|s| s.id == id) {
            return (shell.path.clone(), vec![]);
        }
    }
    resolve_default_shell()
}

/// 终端状态
///
/// **阶段 2 扩充**：从原 4 状态扩到 8 状态，承载 hook 驱动的细粒度生命周期。
/// 注意：所有变体均为单元变体，序列化为 camelCase 字符串（`"thinking"` / `"toolRunning"` ...），
/// 保持与前端 IPC 协议兼容（前端 `TerminalStatusType` 是字符串字面量并集）。
///
/// **工具名不放在枚举里**：序列化为对象会破坏前端协议。工具名由 `SessionStateMachine`
/// 单独维护在 `SessionStateEntry::current_tool_name`，前端通过 SessionStatusInfo 的扩展字段
/// （如果需要）单独获取。
// 序列化恒为 camelCase；反序列化额外用 alias 容忍 PascalCase——MCP 侧
// `waitFor` 参数的 schema 是 `Vec<String>`（枚举取值不进 schema），客户端只能
// 从工具描述猜大小写，实测两个不同的 agent（Claude 与 dsh）第一次都猜成了
// `"Idle"` 并吃了 unknown variant。alias 只影响输入端，输出照旧 camelCase。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionStatus {
    /// 启动中（hook 还没上报第一个事件）
    #[serde(alias = "Initializing")]
    Initializing,
    /// 真·空闲（TurnEnd hook 上报；或 PTY 输出超时的兜底降级）
    #[serde(alias = "Idle")]
    Idle,
    /// 思考中（PromptBefore 后、ToolBefore 前 / Stop 前）
    #[serde(alias = "Thinking")]
    Thinking,
    /// 工具调用中（ToolBefore 上报；工具名见 SessionStateEntry）
    #[serde(alias = "ToolRunning")]
    ToolRunning,
    /// 上下文压缩中（BeforeCompact 上报）
    #[serde(alias = "Compacting")]
    Compacting,
    /// 等待用户输入（Notification permission_prompt / elicitation_*）
    #[serde(alias = "WaitingInput")]
    WaitingInput,
    /// 出错（StopFailure 上报；error_type 由通知层附带）
    #[serde(alias = "Error")]
    Error,
    /// 会话退出
    #[serde(alias = "Exited")]
    Exited,
    /// **已弃用**：留作 PTY ANSI 推断的退化值，新代码应使用具体细分状态
    #[serde(rename = "active", alias = "Active")]
    Active,
}

impl SessionStatus {
    /// 是否处于"正在干活"语义（前端显示绿色家族 / 脉动动效）
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            SessionStatus::Thinking
                | SessionStatus::ToolRunning
                | SessionStatus::Compacting
                | SessionStatus::Active
        )
    }

    /// 是否终止
    pub fn is_terminal(&self) -> bool {
        matches!(self, SessionStatus::Exited)
    }
}

/// kill 的发起来源，随 `session-killed` 事件广播给所有前端。
/// 前端据此分流：user-close/mcp 关标签；orphan-reclaim/daemon-reaper 保留标签
/// 显示进程退出（回收类 kill 可能来自其他实例，静默关标签会造成"面板凭空消失"）。
/// `docs/17-provider-hot-switch.md` 预留的 ProviderSwitch 落地时在此加变体。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KillReason {
    UserClose,
    Mcp,
    OrphanReclaim,
    DaemonReaper,
    LaunchTimeout,
    /// 「重启并续接」：kill 后原位重开，前端保留标签。
    Relaunch,
    #[serde(other)]
    Unknown,
}

impl KillReason {
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("user-close") => KillReason::UserClose,
            Some("mcp") => KillReason::Mcp,
            Some("orphan-reclaim") => KillReason::OrphanReclaim,
            Some("daemon-reaper") => KillReason::DaemonReaper,
            Some("launch-timeout") => KillReason::LaunchTimeout,
            Some("relaunch") => KillReason::Relaunch,
            _ => KillReason::Unknown,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            KillReason::UserClose => "user-close",
            KillReason::Mcp => "mcp",
            KillReason::OrphanReclaim => "orphan-reclaim",
            KillReason::DaemonReaper => "daemon-reaper",
            KillReason::LaunchTimeout => "launch-timeout",
            KillReason::Relaunch => "relaunch",
            KillReason::Unknown => "unknown",
        }
    }
}

/// 终端会话状态信息
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStatusInfo {
    pub session_id: String,
    pub status: SessionStatus,
    pub last_output_at: u64, // 毫秒时间戳
    pub pid: Option<u32>,    // PTY 根进程 PID
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_tool_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_tool_use_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_tool_summary: Option<String>,
    pub updated_at: u64,
    /// OSC 9;4（ConEmu 进度协议）兜底徽章。**独立于 `status`**：`status` 是 hook
    /// 权威的会话状态机跃迁，本字段只驱动标签/侧栏的进度动画，绝不参与状态机
    /// （F5.1）。两者并存时以 `status` 为准、徽章只叠加视觉，不打架（F5.2）。
    /// `None` = 当前无 OSC 进度信号（已清除或 TTL 衰减）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub osc_progress: Option<OscProgressBadge>,
    /// 会话资源策略的下发结果（0.12.22，docs/45：降级必须可见）。
    /// `None` = 不涉及（SSH）/ 未知 / 对端是 0.12.21 的 daemon。
    /// **新增 `SessionStatusInfo` 字段必须同时加进两处去重**：
    /// `terminal_daemon_event_bridge.rs::same_status_payload` 与
    /// `useTerminalStatusStore.ts` 的事件去重。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_policy: Option<ResourcePolicyStatus>,
    /// Job 内存通知水位越线（W5）。`None` = 未越线 / 已回落 / 未设水位 / 旧 daemon。
    /// 同样参与两处去重。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_memory_warning: Option<JobMemoryWarning>,
    /// 运行时种类（`local` / `wsl` / `ssh`），资源管理器据此认出 WSL 根去读 cgroup。
    /// `None` = 旧 daemon / 已退出会话的 dead buffer。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_kind: Option<String>,
    /// WSL 会话的发行版名（W6 cgroup 读数要按发行版批量读）。非 WSL / 旧 daemon 为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wsl_distro: Option<String>,
    /// 重负载门禁排队位次（0.12.22 W8）。`None` = 不在排队。
    /// 门禁本体在 app 侧（orchestrator），当前通过 Tauri 事件 `heavy-queue-changed` 直达前端；
    /// 本字段是状态契约的保留位（daemon 侧门禁 / P7 回填时用），同样受两处去重约束。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heavy_queue: Option<HeavyQueueStatus>,
}

/// 排队位次：1-based `position` / 队列总长 `total`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeavyQueueStatus {
    pub position: u32,
    pub total: u32,
}

/// OSC 9;4 子状态（可序列化，跨界传给前端做徽章动画）。
///
/// 与 `osc_state_detect::ProgressState` 一一对应，但去掉了 `None`——「无进度」
/// 在 `SessionStatusInfo` 里用 `osc_progress: None` 表达，不占一个枚举值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OscProgressState {
    /// 进行中（progress 为百分比）
    Running,
    /// 暂停/等待
    Paused,
    /// 错误
    Error,
    /// 不确定进度（忙但无百分比）
    Indeterminate,
}

/// 前端活动徽章载荷（OSC 9;4 兜底通道）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OscProgressBadge {
    pub state: OscProgressState,
    /// 0-100 百分比；`Indeterminate`/`Paused`/`Error` 下可能无意义（CLI 可省略）。
    pub progress: u8,
}

/// Running/Indeterminate 停更后的 TTL：CLI 崩溃/被 kill 时不会发 `9;4;0` 清除，
/// 靠这个窗口让徽章自然消失，避免「卡死的进度条」。Paused/Error 是黏滞语义
/// （ConEmu 协议要求显式 `9;4;0` 清除），不做 TTL 衰减。
const OSC_PROGRESS_TTL_SECS: u64 = 10;

/// 旁路存储条目：最近一次 OSC 9;4 信号 + 收到时刻（TTL 判定用）。
#[derive(Debug, Clone, Copy)]
struct OscProgressEntry {
    badge: OscProgressBadge,
    seen_at: Instant,
}

impl OscProgressEntry {
    /// TTL 衰减：Running/Indeterminate 超窗返回 None（并应由调用方清条目）；
    /// Paused/Error 黏滞，恒返回 Some。
    fn resolve(&self, now: Instant) -> Option<OscProgressBadge> {
        let sticky = matches!(
            self.badge.state,
            OscProgressState::Paused | OscProgressState::Error
        );
        if sticky {
            return Some(self.badge);
        }
        if now.saturating_duration_since(self.seen_at).as_secs() > OSC_PROGRESS_TTL_SECS {
            None
        } else {
            Some(self.badge)
        }
    }
}

/// 把检测器的 `ProgressState` 映射为可序列化徽章；`None` 子状态返回 `None`
/// （表示清除徽章，调用方据此移除旁路条目）。
fn osc_badge_from_signal(
    state: osc_state_detect::ProgressState,
    progress: u8,
) -> Option<OscProgressBadge> {
    use osc_state_detect::ProgressState as P;
    let mapped = match state {
        P::None => return None,
        P::Running => OscProgressState::Running,
        P::Paused => OscProgressState::Paused,
        P::Error => OscProgressState::Error,
        P::Indeterminate => OscProgressState::Indeterminate,
    };
    Some(OscProgressBadge {
        state: mapped,
        progress,
    })
}

/// 从旁路存储解析当前徽章（含 TTL 衰减 + 过期条目清理）。
/// 自由函数：读线程/等待线程持 `Arc` clone，无法走 `&self` 方法。
fn resolve_osc_progress(
    store: &parking_lot::RwLock<HashMap<String, OscProgressEntry>>,
    session_id: &str,
    now: Instant,
) -> Option<OscProgressBadge> {
    let mut map = store.write();
    let entry = map.get(session_id)?;
    match entry.resolve(now) {
        Some(badge) => Some(badge),
        None => {
            map.remove(session_id);
            None
        }
    }
}

/// OSC 9;4 进度信号落盘到旁路存储（F5 独立徽章通道）。
///
/// 只处理 `Progress` 变体，其余信号静默忽略。`9;4;0`（`ProgressState::None`）
/// 映射为 `None` → 移除条目（ConEmu 协议的显式清除）；其余状态写入/覆盖条目
/// 并刷新 `seen_at`（TTL 基准）。**绝不触碰状态机**（F5.1）。
fn apply_osc_progress_signal(
    store: &parking_lot::RwLock<HashMap<String, OscProgressEntry>>,
    session_id: &str,
    signal: &osc_state_detect::OscSignal,
) {
    use osc_state_detect::OscSignal;
    let OscSignal::Progress { state, progress } = signal else {
        return;
    };
    match osc_badge_from_signal(*state, *progress) {
        Some(badge) => {
            store.write().insert(
                session_id.to_string(),
                OscProgressEntry {
                    badge,
                    seen_at: Instant::now(),
                },
            );
        }
        None => {
            store.write().remove(session_id);
        }
    }
}

// ============ 输出缓冲区 ============

/// 剥离 ANSI 转义序列，返回纯文本
fn strip_ansi(data: &str) -> String {
    let bytes = strip_ansi_escapes::strip(data.as_bytes());
    String::from_utf8_lossy(&bytes).to_string()
}

/// attach-existing 时用于重建终端画面的原始 VT 回放缓冲区
struct ReplayBuffer {
    chunks: VecDeque<String>,
    total_bytes: usize,
    max_bytes: usize,
    buffer_mode: TerminalBufferMode,
    /// checkpoint 世代：创建时生成，daemon 重启 / 会话重建后必不相同，
    /// 用于拒收旧世代照片（评审修订 2 的第四拒收态）。
    epoch: u64,
    /// 会话起点以来累计推入的 raw 字节数（seq 记账，只增不减）。
    pushed_seq: u64,
    /// 窗口起点 seq：front-drop 丢弃 chunk 时前移被丢字节数。
    /// 不变式：`pushed_seq - window_start_seq == total_bytes`。
    window_start_seq: u64,
    /// 前端上传的画面照片（M3b-1 只存不裁剪；锚定裁剪属 M3b-4）。
    checkpoint: Option<TerminalCheckpoint>,
    /// PTY 尺寸变更记录（seq = 变更时的 pushed_seq），按 seq 升序。
    /// 保留「≤ window_start_seq 的最后一条」作窗口起点尺寸，更早的随淘汰裁掉。
    geometry_marks: VecDeque<GeometryMark>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GeometryMark {
    seq: u64,
    cols: u16,
    rows: u16,
}

/// 生成 ReplayBuffer 的 checkpoint epoch：UNIX 毫秒 << 16 | 进程内单调计数低位。
/// 同进程内连续创建（同毫秒）靠低位区分；跨进程（daemon 重启）靠时间戳区分。
fn generate_checkpoint_epoch() -> u64 {
    use std::sync::atomic::AtomicU64;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let low = COUNTER.fetch_add(1, Ordering::Relaxed) & 0xFFFF;
    (millis << 16) | low
}

/// 读取终端输出的返回类型
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionOutput {
    pub session_id: String,
    pub lines: Vec<String>,
    /// True only with an OS wait result, never a hook's synthetic Exited status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exited: Option<bool>,
    /// True only after a persisted output file was successfully read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained: Option<bool>,
}

impl ReplayBuffer {
    fn new(max_bytes: usize) -> Self {
        Self {
            chunks: VecDeque::new(),
            total_bytes: 0,
            max_bytes,
            buffer_mode: TerminalBufferMode::Normal,
            epoch: generate_checkpoint_epoch(),
            pushed_seq: 0,
            window_start_seq: 0,
            checkpoint: None,
            geometry_marks: VecDeque::new(),
        }
    }

    /// 记录 PTY 尺寸：之后推入的字节按此尺寸渲染。同 seq 的连续 resize 只留最后一次。
    fn record_geometry(&mut self, cols: u16, rows: u16) {
        if let Some(last) = self.geometry_marks.back_mut() {
            if last.cols == cols && last.rows == rows {
                return;
            }
            if last.seq == self.pushed_seq {
                last.cols = cols;
                last.rows = rows;
                self.dedupe_last_geometry();
                return;
            }
        }
        self.geometry_marks.push_back(GeometryMark {
            seq: self.pushed_seq,
            cols,
            rows,
        });
    }

    /// 改写末条后若与前一条同尺寸则合并，保持「相邻记录尺寸不同」。
    fn dedupe_last_geometry(&mut self) {
        let len = self.geometry_marks.len();
        if len >= 2 {
            let (prev, last) = (self.geometry_marks[len - 2], self.geometry_marks[len - 1]);
            if prev.cols == last.cols && prev.rows == last.rows {
                self.geometry_marks.pop_back();
            }
        }
    }

    /// 窗口起点前移后丢掉已无用的尺寸记录，只留起点处生效的那条。
    fn prune_geometry_marks(&mut self) {
        while self.geometry_marks.len() >= 2 && self.geometry_marks[1].seq <= self.window_start_seq
        {
            self.geometry_marks.pop_front();
        }
    }

    /// delta（从 start_seq 起的保留字节拼接串）的起点尺寸与窗口内 resize 点。
    /// offset 按 UTF-16 码元计，直接对应前端 JS 字符串下标。
    fn delta_geometry_from(
        &self,
        start_seq: u64,
    ) -> (Option<TerminalGeometry>, Vec<TerminalDeltaResize>) {
        let start = self
            .geometry_marks
            .iter()
            .take_while(|mark| mark.seq <= start_seq)
            .last()
            .map(|mark| TerminalGeometry {
                cols: mark.cols,
                rows: mark.rows,
            });
        let mut pending = self
            .geometry_marks
            .iter()
            .filter(|mark| mark.seq > start_seq)
            .peekable();
        let mut resizes = Vec::new();
        let mut seq = self.window_start_seq;
        let mut offset = 0u64;
        for chunk in &self.chunks {
            while let Some(mark) = pending.next_if(|mark| mark.seq <= seq) {
                resizes.push(TerminalDeltaResize {
                    offset,
                    cols: mark.cols,
                    rows: mark.rows,
                });
            }
            if seq >= start_seq {
                offset += chunk.encode_utf16().count() as u64;
            }
            seq += chunk.len() as u64;
        }
        // 最后一个 chunk 之后的 resize（输出静止期改的尺寸）落在 delta 末尾。
        resizes.extend(pending.map(|mark| TerminalDeltaResize {
            offset,
            cols: mark.cols,
            rows: mark.rows,
        }));
        (start, resizes)
    }

    fn push(&mut self, data: &str) {
        if data.is_empty() {
            return;
        }

        self.update_buffer_mode(data);

        let chunk_len = data.len();
        self.chunks.push_back(data.to_string());
        self.total_bytes += chunk_len;
        self.pushed_seq += chunk_len as u64;

        self.evict_front();
    }

    fn shrink(&mut self, max_bytes: usize) {
        self.max_bytes = max_bytes;
        self.evict_front();
    }

    /// front-drop 淘汰到 max_bytes 以内，同步前移窗口起点并复查照片有效性。
    fn evict_front(&mut self) {
        while self.total_bytes > self.max_bytes {
            let Some(front) = self.chunks.pop_front() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(front.len());
            self.window_start_seq += front.len() as u64;
        }
        self.prune_geometry_marks();
        // 窗口推过锚点 → 照片与保留字节之间出现缝隙，整体作废（宁可截史不可花屏）。
        if self
            .checkpoint
            .as_ref()
            .is_some_and(|cp| cp.anchor_seq < self.window_start_seq)
        {
            self.checkpoint = None;
        }
    }

    /// 存储前端上传的画面照片。校验顺序：too-large → epoch → stale → gap → future。
    /// 本批不裁剪 chunks（锚定裁剪属 M3b-4）。
    fn store_checkpoint(&mut self, cp: TerminalCheckpoint) -> StoreCheckpointOutcome {
        if cp.snapshot_ansi.len() > CHECKPOINT_SNAPSHOT_MAX_BYTES {
            return StoreCheckpointOutcome::RejectedTooLarge;
        }
        if cp.checkpoint_epoch != self.epoch {
            return StoreCheckpointOutcome::RejectedEpochMismatch;
        }
        if self
            .checkpoint
            .as_ref()
            .is_some_and(|existing| cp.anchor_seq <= existing.anchor_seq)
        {
            return StoreCheckpointOutcome::RejectedStaleAnchor;
        }
        if cp.anchor_seq < self.window_start_seq {
            return StoreCheckpointOutcome::RejectedAnchorGap;
        }
        if cp.anchor_seq > self.pushed_seq {
            return StoreCheckpointOutcome::RejectedFutureAnchor;
        }
        let anchor_seq = cp.anchor_seq;
        self.checkpoint = Some(cp);
        if CHECKPOINT_ANCHORING_ENABLED {
            // 锚定裁剪（M3b-4）：photo 已涵盖 anchor 之前全部字节的渲染效果，
            // 裁掉它们即把窗口语义从「会话起点 8MB」换成「photo + delta」。
            // 只裁整段（anchor 必落 chunk 边界，「丢弃只能整段」不变式无痛）。
            self.trim_before_anchor(anchor_seq);
        }
        StoreCheckpointOutcome::Accepted { anchor_seq }
    }

    /// 裁掉「整段位于 anchor 之前」的 chunks（起点 seq 与终点 seq 都 ≤ anchor）。
    /// 与 evict_front 的容量淘汰共用 window_start_seq 记账；不会裁过 anchor，
    /// 照片经本函数永不失效。
    fn trim_before_anchor(&mut self, anchor_seq: u64) {
        while let Some(front) = self.chunks.front() {
            let front_end = self.window_start_seq + front.len() as u64;
            if front_end > anchor_seq {
                break;
            }
            let front = self.chunks.pop_front().expect("front checked above");
            self.total_bytes = self.total_bytes.saturating_sub(front.len());
            self.window_start_seq += front.len() as u64;
        }
        self.prune_geometry_marks();
        debug_assert!(
            self.checkpoint
                .as_ref()
                .is_none_or(|cp| cp.anchor_seq >= self.window_start_seq),
            "trim_before_anchor must never invalidate the checkpoint"
        );
    }

    /// 是否需要催前端补拍：有效照片存在且 anchor 之后已积累超过阈值的新字节。
    /// **无照片（或照片已失效）不催**——首拍由前端边沿触发（M3b-2 补拍语义）。
    fn needs_checkpoint(&self, threshold_bytes: u64) -> bool {
        match self.checkpoint.as_ref() {
            Some(cp)
                if cp.checkpoint_epoch == self.epoch && cp.anchor_seq >= self.window_start_seq =>
            {
                self.pushed_seq.saturating_sub(cp.anchor_seq) > threshold_bytes
            }
            _ => false,
        }
    }

    /// 结构化恢复快照：有效照片时 photo + anchor 之后的保留字节作 delta；
    /// 无照片或已失效时 checkpoint: None + delta = 全窗口拼接（等价 snapshot().data）。
    fn recovery_snapshot(&self) -> TerminalRecoverySnapshot {
        let valid_checkpoint = self.checkpoint.as_ref().filter(|cp| {
            cp.checkpoint_epoch == self.epoch && cp.anchor_seq >= self.window_start_seq
        });
        let (checkpoint, delta, delta_start_seq) = match valid_checkpoint {
            Some(cp) => (
                Some(cp.clone()),
                self.concat_chunks_from(cp.anchor_seq),
                cp.anchor_seq,
            ),
            None => (None, self.snapshot().data, self.window_start_seq),
        };
        let (delta_geometry, delta_resizes) = self.delta_geometry_from(delta_start_seq);
        TerminalRecoverySnapshot {
            checkpoint,
            delta,
            buffer_mode: self.buffer_mode,
            end_seq: self.pushed_seq,
            checkpoint_epoch: self.epoch,
            delta_geometry,
            delta_resizes,
        }
    }

    /// 按序拼接「起点 seq ≥ anchor」的 chunk。push 以 chunk 为单位、seq 按 chunk
    /// 累加，前端见到的任何 endSeq 必落 chunk 边界；anchor 落在 chunk 中间理论
    /// 不该发生，按保守整段包含（重复优于丢字）并在 debug_assert 里抓。
    fn concat_chunks_from(&self, anchor_seq: u64) -> String {
        let mut seq = self.window_start_seq;
        let mut delta = String::new();
        for chunk in &self.chunks {
            let end = seq + chunk.len() as u64;
            if seq >= anchor_seq {
                delta.push_str(chunk);
            } else if end > anchor_seq {
                debug_assert!(
                    false,
                    "checkpoint anchor {anchor_seq} fell inside a chunk [{seq}, {end})"
                );
                delta.push_str(chunk);
            }
            seq = end;
        }
        delta
    }

    fn snapshot(&self) -> TerminalReplaySnapshot {
        // 锚定裁剪后（M3b-4）旧端点必须仍返回完整画面：photo + 保留字节拼接串。
        // 两张照片之间拼接串保持前缀增长；photo rebase 时轮询差分走一次
        // desync（M3b-0 已修好该路）。未裁剪 / 无照片时行为逐字节等于旧实现。
        let photo = self
            .checkpoint
            .as_ref()
            .filter(|cp| {
                CHECKPOINT_ANCHORING_ENABLED
                    && cp.checkpoint_epoch == self.epoch
                    && cp.anchor_seq >= self.window_start_seq
            })
            .map(|cp| cp.snapshot_ansi.as_str())
            .unwrap_or("");
        let mut data = String::with_capacity(photo.len() + self.total_bytes);
        data.push_str(photo);
        for chunk in &self.chunks {
            data.push_str(chunk);
        }
        TerminalReplaySnapshot {
            data,
            buffer_mode: self.buffer_mode,
        }
    }

    fn update_buffer_mode(&mut self, data: &str) {
        let bytes = data.as_bytes();
        let mut i = 0;
        while i + 4 < bytes.len() {
            if bytes[i] == 0x1b && bytes[i + 1] == b'[' && bytes[i + 2] == b'?' {
                let mut j = i + 3;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j >= bytes.len() {
                    break;
                }

                let code = &data[i + 3..j];
                let action = bytes[j];
                let is_alt_screen = matches!(code, "47" | "1047" | "1049");
                if is_alt_screen {
                    match action {
                        b'h' => self.buffer_mode = TerminalBufferMode::Alternate,
                        b'l' => self.buffer_mode = TerminalBufferMode::Normal,
                        _ => {}
                    }
                }
                i = j;
            }
            i += 1;
        }
    }
}

/// A quiet read alone is normal. Only unanswered input permits one recovery probe.
/// 终端会话
struct TerminalSession {
    launch_id: Option<String>,
    project_path: String,
    runtime_kind: String,
    /// WSL 发行版（runtime_kind == "wsl" 时有值），随状态上报给资源管理器。
    wsl_distro: Option<String>,
    /// 这条会话跑的是哪个 CLI。submit 时据此判断目标是不是带 composer 的 TUI——
    /// 纯 shell 与 TUI agent 对「多行文本里的换行」期待相反。
    cli_tool: CliTool,
    process: Arc<dyn PtyProcess>,
    writer_tx: mpsc::SyncSender<WriterCommand>,
    status: Arc<Mutex<SessionStatus>>,
    /// Daemon sessions receive hook statuses over HTTP without owning the app's
    /// state machine. Keep the same 30s authority window in the PTY process.
    hook_updated_at: Arc<Mutex<Option<Instant>>>,
    exit_code: Arc<Mutex<Option<i32>>>,
    last_output_at: Arc<Mutex<Instant>>,
    /// reader 线程取消标志：kill() 设置为 true，reader 线程检查后退出
    cancelled: Arc<AtomicBool>,
    /// 输出缓冲区（ANSI 已剥离的纯文本行）
    output_buffer: Arc<Mutex<OutputBuffer>>,
    /// attach-existing 时重建屏幕用的原始 VT 缓冲
    replay_buffer: Arc<Mutex<ReplayBuffer>>,
    /// TUI 已通过 DECSET 2004 宣告可接收 bracketed paste。
    paste_ready: Arc<AtomicBool>,
    /// 投递记账（B-5）：已 emit 但前端未确认的字节数，Stage 3 的暂停水位输入。
    output_flow: Arc<OutputFlowGate>,
    /// reader 心跳：把「卡在 read()」和 gate park 分开。
    reader_watch: Arc<ReaderIoWatch>,
    /// Managed Pi launches own an isolated adapter state directory. Native Pi
    /// has no descriptor and therefore never reaches this cleanup path.
    managed_pi_state_cleanup: Option<PiManagedStateCleanup>,
    /// WSL managed Pi state lives under the distribution user's home, so it
    /// needs its own cleanup descriptor instead of the local adapter root.
    managed_wsl_pi_state_cleanup: Option<WslManagedPiStateCleanup>,
}

/// Keeps adapter-created managed Pi state owned by the launch until the PTY
/// session has been registered. Every early return after Pi builds its command
/// then tears down the isolated directory automatically.
struct PendingPiManagedStateCleanup {
    cleanup: Option<PiManagedStateCleanup>,
}

impl PendingPiManagedStateCleanup {
    fn new(cleanup: Option<PiManagedStateCleanup>) -> Self {
        Self { cleanup }
    }

    fn disarm(&mut self) {
        self.cleanup = None;
    }
}

impl Drop for PendingPiManagedStateCleanup {
    fn drop(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            cleanup.cleanup();
        }
    }
}

/// The WSL Pi directory only exists after the PTY begins its WSL launch. Keep
/// its cleanup descriptor armed until the terminal session owns it, including
/// the narrow cancellation window after a PTY has been spawned.
struct PendingWslManagedPiStateCleanup {
    cleanup: Option<WslManagedPiStateCleanup>,
}

impl PendingWslManagedPiStateCleanup {
    fn new(cleanup: Option<WslManagedPiStateCleanup>) -> Self {
        Self { cleanup }
    }

    fn disarm(&mut self) {
        self.cleanup = None;
    }
}

impl Drop for PendingWslManagedPiStateCleanup {
    fn drop(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            cleanup.cleanup();
        }
    }
}

struct LaunchReservation<'a> {
    active_launches: &'a Mutex<HashSet<String>>,
    launch_id: String,
}

impl Drop for LaunchReservation<'_> {
    fn drop(&mut self) {
        if let Ok(mut active_launches) = self.active_launches.lock() {
            active_launches.remove(&self.launch_id);
        }
    }
}

/// Orchestrator 连接信息（port + token），启动后注入
#[derive(Debug, Clone)]
pub struct OrchestratorInfo {
    pub port: u16,
    pub token: String,
}

/// 探测 loopback 端口上是否为**我们自己的** orchestrator。
///
/// 仅做裸 TCP connect 不够：orchestrator 端口是 OS 随机分配的，宿主退出后可能被
/// 无关本地进程回收；裸 connect 会误判可达，进而把真实 token 注入陌生进程。
/// 这里改为对 `/api/health` 发一个最小 HTTP 请求，校验返回体是本 orchestrator 独有的
/// `{"status":"ok"}`——陌生监听者不会实现该路由与该载荷，从而杜绝 token 外泄。
pub fn local_orchestrator_endpoint_reachable(port: u16, data_dir: &std::path::Path) -> bool {
    use std::io::{Read, Write};

    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(250))
    else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));

    let request =
        "GET /api/health HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n".as_bytes();
    if stream.write_all(request).is_err() {
        return false;
    }

    let mut response = Vec::with_capacity(256);
    let mut buf = [0_u8; 256];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                response.extend_from_slice(&buf[..n]);
                if response.len() > 4096 {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    let text = String::from_utf8_lossy(&response);
    let manifest =
        std::fs::read_to_string(data_dir.join(orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE))
            .ok()
            .filter(|content| {
                orchestrator_manifest::parse_endpoint(content).is_some_and(|(p, _)| p == port)
            })
            .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok());
    orchestrator_manifest::health_matches_manifest(&text, manifest.as_ref())
}

struct DeadBufferEntry {
    output_buffer: Arc<Mutex<OutputBuffer>>,
    replay_buffer: Arc<Mutex<ReplayBuffer>>,
    created_at: Instant,
    exit_code: Arc<Mutex<Option<i32>>>,
    pid: Option<u32>,
    last_output_at: u64,
}

/// resume 会话退出时，这次的输出是否不该落盘成冷重放用的 `.output`。
///
/// - 明确的「目标不存在」（Claude `No conversation found` 等）：整段输出就是报错，
///   一律不重放。
/// - 其他错误特征只在很快退出时才算失败启动：用户正常对话过一阵、输出里恰好有
///   "error" 再退出，那份画面仍值得重放。
pub(crate) fn should_suppress_cold_replay(
    matched_pattern: Option<&str>,
    elapsed: std::time::Duration,
) -> bool {
    match matched_pattern {
        Some("no conversation found" | "session not found") => true,
        Some(_) => elapsed < std::time::Duration::from_secs(15),
        None => false,
    }
}

/// A session's exit code, filled by its wait thread when the process is reaped.
type ExitCodeSlot = Arc<Mutex<Option<i32>>>;

/// 终端服务 - 管理多个 PTY 会话
pub struct TerminalService {
    sessions: Arc<Mutex<HashMap<String, TerminalSession>>>,
    /// Launch ids currently being created. This closes duplicate/retry races before a session id
    /// exists, while the session map remains the source of truth after registration.
    active_launches: Mutex<HashSet<String>>,
    /// One-shot launch ids cancelled by an outer deadline before a session id was available.
    cancelled_launches: Mutex<HashMap<String, Instant>>,
    /// 已退出会话的缓冲区，保留 5 分钟供事后读取
    dead_buffers: Arc<Mutex<HashMap<String, DeadBufferEntry>>>,
    /// resume 失败退出的会话：输出不落盘成冷重放用的 `.output`（见
    /// `should_suppress_cold_replay`）。与 dead_buffers 同口径 5 分钟过期。
    cold_replay_suppressed: Arc<Mutex<HashMap<String, Instant>>>,
    settings_service: Arc<SettingsService>,
    provider_service: Arc<ProviderService>,
    notifier: parking_lot::RwLock<Option<Arc<dyn SessionNotifier>>>,
    emitter: parking_lot::RwLock<Option<Arc<dyn EventEmitter>>>,
    app_paths: Arc<AppPaths>,
    /// Orchestrator 连接信息，setup 阶段设置
    orchestrator_info: Mutex<Option<OrchestratorInfo>>,
    /// hook 驱动的会话状态机（阶段 2.8 setter 注入；用于 ANSI 推断降级判定）
    state_machine: Arc<Mutex<Option<Arc<crate::services::SessionStateMachine>>>>,
    /// Spec 服务（终端启动时自动注入 active spec prompt）
    spec_service: Mutex<Option<Arc<SpecService>>>,
    /// CLI 工具适配器注册表
    cli_registry: Arc<CliToolRegistry>,
    /// 项目级 CLI hooks 服务
    project_cli_hooks_service: Arc<ProjectCliHooksService>,
    ssh_credential_service: Arc<SshCredentialService>,
    ssh_connection_service: Arc<SshConnectionService>,
    /// 共享 MCP 服务引用（setup 阶段注入）
    shared_mcp_service: parking_lot::RwLock<Option<Arc<crate::services::SharedMcpService>>>,
    /// daemon 模式下由 control 通道推送的共享 MCP running URL 表。
    /// None = 从未收到推送（旧 app / 尚未连接）；Some(空 map) = 明确告知当前没有 running server。
    /// in-process 模式恒为 None，走 shared_mcp_service.get_running_servers_urls() 原路径。
    shared_mcp_url_override: parking_lot::RwLock<Option<HashMap<String, String>>>,
    /// Tauri 打包资源目录。Linux 安装布局下它不一定与主程序同目录。
    sidecar_resource_dir: parking_lot::RwLock<Option<PathBuf>>,
    launch_profile_service: parking_lot::RwLock<Option<Arc<LaunchProfileService>>>,
    workspace_service: parking_lot::RwLock<Option<Arc<WorkspaceService>>>,
    /// 每个 session 独立串行化所有输入写入，避免键盘输入、粘贴和 submit 互相交错。
    // Arc 以便自然退出的 wait 线程也能清理条目（kill 走 &self，wait 走 move 闭包）
    input_mutexes: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    /// OSC 9;4 进度徽章旁路存储（F5）。**独立于 `SessionStateEntry`**：往状态机
    /// 条目里塞 progress 会污染 `last_hook_event_at`（被 `seconds_since_last_hook`
    /// 用作 hook 活跃判定），给无 hook 的 OSC-only CLI 误关 ANSI 推断降级。
    /// 生命周期：read 线程写入、build_session_status_info 读取（含 TTL 衰减）、
    /// 会话结束（wait 线程 / kill）清条目。
    osc_progress_store: Arc<parking_lot::RwLock<HashMap<String, OscProgressEntry>>>,
    /// 会话资源策略下发结果（spawn 时从 `PtySpawnResult` 带回，`set_resource_policy` 更新），
    /// 由 `build_session_status_info` 注入状态；生命周期同 `osc_progress_store`。
    resource_policy_store: Arc<parking_lot::RwLock<HashMap<String, ResourcePolicyStatus>>>,
    /// Job 内存通知越线（W5）：完成端口监听线程写入、`clear_job_memory_warning` 清除并
    /// 重新武装水位；生命周期同上两个旁路存储。
    job_memory_warning_store: Arc<parking_lot::RwLock<HashMap<String, JobMemoryWarning>>>,
}

/// Job 越线回调推状态时需要的会话上下文；spawn 之后才齐，故用 OnceLock 延迟填充。
/// 回调在上下文就位前触发（理论上只有微秒级窗口）就只落存储不推事件，由下一次
/// 常规状态发射自然带出。
struct JobMemoryEmitContext {
    status: Arc<Mutex<SessionStatus>>,
    pid: u32,
    runtime_kind: String,
    wsl_distro: Option<String>,
}

struct SshAuthRuntime {
    prompt_buffer: String,
    saved_password: String,
    auto_response_sent: bool,
}

enum WriterCommand {
    Write {
        data: Vec<u8>,
        ack: mpsc::Sender<Result<(), String>>,
    },
}

const TERMINAL_WRITE_CHUNK_SIZE: usize = 16 * 1024;
const TERMINAL_WRITE_ACK_TIMEOUT: Duration = Duration::from_secs(5);
const LIVE_OUTPUT_MAX_LINES: usize = 20_000;
const LIVE_OUTPUT_MAX_BYTES: usize = 20 * 1024 * 1024;
const LIVE_REPLAY_MAX_BYTES: usize = 8 * 1024 * 1024;
/// replay 环形缓冲的**地板**。上限随用户 scrollback 缩放（见
/// `live_replay_max_bytes`），但不低于这个值——低于一屏历史的重放没有意义。
const LIVE_REPLAY_MIN_BYTES: usize = LIVE_REPLAY_MAX_BYTES;
/// 每行 scrollback 折算的字节数：80 列文本 + 转义序列开销的经验值。
/// 上限是**内存界**而非精确的保留量承诺（照 Orca `terminal-scrollback-policy.ts:36-44`）。
const REPLAY_BYTES_PER_SCROLLBACK_ROW: usize = 120;

/// 按用户的 scrollback 设置算 replay 上限。
///
/// 固定 8MB 的问题：把 scrollback 调到 50k 行的用户，其 replay 窗口装不下他本该
/// 保留的历史，attach/desync 重建时白白截史。取 `max(地板, rows × 120)` 让上限
/// 跟着设置走。
fn live_replay_max_bytes(scrollback_rows: u32) -> usize {
    LIVE_REPLAY_MIN_BYTES.max(scrollback_rows as usize * REPLAY_BYTES_PER_SCROLLBACK_ROW)
}
/// PTY reader → 合批线程的有界通道容量（B-1）。与 WS 层对齐
/// （`ws_emitter.rs` SESSION_CHANNEL_CAPACITY = 256）。生产者暂停是主机制，
/// 这里只在闸门被关掉 / 对端无回执能力 / 洪流快过闸门时兜底。
const OUTPUT_BATCH_CHANNEL_CAPACITY: usize = 256;

/// M3b-4 锚定开关：照片被接受后裁掉 anchor 之前的 chunks（内存从「会话起点
/// 8MB 环」变「照片 + 照片之后的 delta」）。
///
/// **回退语义（评审修订 4，诚实版）**：翻回 false 只保证「新照片停止触发
/// 裁剪 + 恢复路径回落」；已被裁剪的会话历史不可恢复——那些会话接受
/// scrollback 深度损失（画面完整性不受影响：photo 涵盖被裁剪字节的渲染
/// 效果）。不承诺无损热回退。
const CHECKPOINT_ANCHORING_ENABLED: bool = true;
/// 前端上传照片（snapshot_ansi）的体积上限，超过即拒收。
const CHECKPOINT_SNAPSHOT_MAX_BYTES: usize = 8 * 1024 * 1024;
const DEAD_OUTPUT_MAX_LINES: usize = 20_000;
const DEAD_OUTPUT_MAX_BYTES: usize = 10 * 1024 * 1024;
const DEAD_REPLAY_MAX_BYTES: usize = 4 * 1024 * 1024;
const SUBMIT_TEXT_MAX_BYTES: usize = 256 * 1024;
const BRACKETED_PASTE_START: &str = "\x1b[200~";
const BRACKETED_PASTE_END: &str = "\x1b[201~";
const PASTE_READY_SUBMIT_DELAY_MS: u64 = 200;

/// 把文本包进终端 bracketed-paste 协议，并移除所有内嵌结束标记。
///
/// 在完整字符串上清洗后才进入分块写入，因此结束标记即使原输入跨调用方分片拼接，
/// 也无法提前逃逸粘贴块。
pub fn wrap_bracketed_paste(text: &str) -> String {
    let sanitized = text.replace(BRACKETED_PASTE_END, "");
    let mut wrapped = String::with_capacity(
        BRACKETED_PASTE_START.len() + sanitized.len() + BRACKETED_PASTE_END.len(),
    );
    wrapped.push_str(BRACKETED_PASTE_START);
    wrapped.push_str(&sanitized);
    wrapped.push_str(BRACKETED_PASTE_END);
    wrapped
}

fn is_native_slash_command(text: &str) -> bool {
    let Some(command) = text.strip_prefix('/') else {
        return false;
    };
    let name = command.split(' ').next().unwrap_or_default();
    !name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b':'))
        && !text.chars().any(char::is_control)
}

fn submit_delay_ms(text_len: usize, paste_ready: bool) -> u64 {
    if paste_ready {
        PASTE_READY_SUBMIT_DELAY_MS
    } else {
        std::cmp::min(200 + (text_len as u64 / 512) * 30, 5000)
    }
}

fn summarize_input_bytes(data: &[u8]) -> serde_json::Value {
    serde_json::json!({ "charCount": String::from_utf8_lossy(data).chars().count(), "utf8Bytes": data.len() })
}

fn spawn_terminal_writer(
    session_id: String,
    mut writer: Box<dyn Write + Send>,
) -> std::io::Result<mpsc::SyncSender<WriterCommand>> {
    let (writer_tx, writer_rx) = mpsc::sync_channel::<WriterCommand>(64);

    crate::pty::thread::spawn_named("cc-panes-pty-writer", move || {
        let mut logged_first_write = false;
        while let Ok(command) = writer_rx.recv() {
            match command {
                WriterCommand::Write { data, ack } => {
                    // INFO 级首笔写入：「应用里输入无反应」取证的分界点——daemon 收没收
                    // 到 IPC 写入，一条日志即可分辨（debug 级 trace 生产版不可见）。
                    if !logged_first_write {
                        logged_first_write = true;
                        info!(
                            session_id = %session_id,
                            input = %summarize_input_bytes(&data),
                            "terminal-input.info pty.writer.first-write"
                        );
                    }
                    debug!(
                        session_id = %session_id,
                        input = %summarize_input_bytes(&data),
                        "terminal-input.trace pty.writer.write"
                    );
                    let result = writer
                        .write_all(&data)
                        .and_then(|_| writer.flush())
                        .map_err(|error| error.to_string());
                    let should_stop = result.is_err();
                    let _ = ack.send(result);

                    if should_stop {
                        warn!(session_id = %session_id, "Terminal writer stopped after write error");
                        break;
                    }
                }
            }
        }
    })?;

    Ok(writer_tx)
}

fn write_via_writer_tx(writer_tx: &mpsc::SyncSender<WriterCommand>, data: Vec<u8>) -> Result<()> {
    if data.is_empty() {
        return Ok(());
    }

    let (ack_tx, ack_rx) = mpsc::channel();
    writer_tx
        .try_send(WriterCommand::Write { data, ack: ack_tx })
        .map_err(|error| match error {
            mpsc::TrySendError::Full(_) => anyhow!("Terminal input queue is full"),
            mpsc::TrySendError::Disconnected(_) => anyhow!("Terminal writer is closed"),
        })?;

    match ack_rx.recv_timeout(TERMINAL_WRITE_ACK_TIMEOUT) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(anyhow!(error)),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(anyhow!("Terminal write timed out")),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(anyhow!("Terminal writer stopped")),
    }
}

/// ConPTY style-only 空闲帧：\x1b[39m\x1b[49m\x1b[59m\x1b[0m\x1b[?25l  (25 字节)
#[cfg_attr(not(windows), allow(dead_code))]
const CONPTY_STYLE_ONLY: &[u8] = b"\x1b[39m\x1b[49m\x1b[59m\x1b[0m\x1b[?25l";

/// 跨块缓冲状态，仅保留 carry 用于处理被拆分到两次 read() 的模式
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Default)]
struct WindowsOutputSanitizeState {
    carry: Vec<u8>,
}

/// 单次线性扫描剥离 ConPTY 光标渲染伪影
///
/// ConPTY 光标重绘的实际字节序列：
///   模式 A: \x08 <any_char> \x1b[7m <space>           (7 字节) — 退格+重绘原字符+反显空格
///   模式 D: \x1b[39m\x1b[49m\x1b[59m\x1b[0m\x1b[?25l  (25 字节) — style-only 空闲帧
///
/// 注意：旧版模式 B (\x1b[27m) 和模式 C (\x1b[7m <space>) 已移除。
/// 它们是标准的 SGR 反显序列，无条件剥离会导致 vim/less 等 TUI 应用渲染乱码。
/// 残留的 \x1b[27m 传到 xterm.js 后是无害的（当前无反显则为 no-op）。
#[cfg_attr(not(windows), allow(dead_code))]
fn strip_conpty_artifacts(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        // 模式 A：\x08 <any_char> \x1b[7m <space>  (7 字节)
        // 光标重绘：退格 + 重绘原字符 + 反显空格
        if i + 7 <= data.len()
            && data[i] == 0x08
            && data[i + 2] == 0x1b
            && data[i + 3] == 0x5b
            && data[i + 4] == 0x37
            && data[i + 5] == 0x6d
            && data[i + 6] == 0x20
        {
            i += 7;
            continue;
        }

        // 模式 D：style-only 空闲帧 (25 字节)
        if i + CONPTY_STYLE_ONLY.len() <= data.len() && data[i..].starts_with(CONPTY_STYLE_ONLY) {
            i += CONPTY_STYLE_ONLY.len();
            continue;
        }

        out.push(data[i]);
        i += 1;
    }
    out
}

/// 检测数据末尾是否是某个可识别模式的不完整前缀
///
/// 返回需要保留到下一次 read() 的尾部字节数。
/// 所有模式的起始字节是 0x08 或 0x1b，只需检查以这些字节开头的后缀。
#[cfg_attr(not(windows), allow(dead_code))]
fn trailing_partial_len(input: &[u8]) -> usize {
    if input.is_empty() {
        return 0;
    }

    // 最长模式 25 字节（CONPTY_STYLE_ONLY），检查范围 = min(24, input.len())
    let max_check = 24.min(input.len());

    for suffix_len in (1..=max_check).rev() {
        let start = input.len() - suffix_len;
        let suffix = &input[start..];
        let first = suffix[0];

        // 只有 0x08 或 0x1b 才可能是模式起始
        if first != 0x08 && first != 0x1b {
            continue;
        }

        if is_prefix_of_any_pattern(suffix) {
            return suffix_len;
        }
    }

    0
}

/// 检查 `data` 是否是任意一个可识别模式的前缀（但不是完整匹配）
#[cfg_attr(not(windows), allow(dead_code))]
fn is_prefix_of_any_pattern(data: &[u8]) -> bool {
    let len = data.len();

    // 模式 A: \x08 <any> \x1b[7m <space>  (7 字节)
    // 前缀长度 1: \x08
    // 前缀长度 2: \x08 <any>  — 任意第二字节都合法
    // 前缀长度 3..6: 后续字节固定
    if len < 7 && data[0] == 0x08 {
        if len == 1 || len == 2 {
            return true;
        }
        // len >= 3: data[2] == 0x1b
        let pattern_tail: &[u8] = &[0x1b, 0x5b, 0x37, 0x6d, 0x20];
        if data[2..] == pattern_tail[..len - 2] {
            return true;
        }
    }

    // 模式 D: CONPTY_STYLE_ONLY  (25 字节)
    len < CONPTY_STYLE_ONLY.len() && data[0] == 0x1b && data[..] == CONPTY_STYLE_ONLY[..len]
}

#[cfg(windows)]
fn sanitize_windows_output(
    chunk: &[u8],
    state: &mut WindowsOutputSanitizeState,
    disable_sanitize: bool,
) -> Vec<u8> {
    if disable_sanitize {
        return chunk.to_vec();
    }

    // 合并上次遗留的 carry 和本次 chunk
    let mut combined = Vec::with_capacity(state.carry.len() + chunk.len());
    combined.extend_from_slice(&state.carry);
    combined.extend_from_slice(chunk);
    state.carry.clear();

    // 检测末尾是否有不完整的模式前缀，保留到下次
    let keep_len = trailing_partial_len(&combined);
    if keep_len > 0 {
        let split_at = combined.len() - keep_len;
        state.carry.extend_from_slice(&combined[split_at..]);
        combined.truncate(split_at);
    }

    if combined.is_empty() {
        return Vec::new();
    }

    strip_conpty_artifacts(&combined)
}

/// UTF-8 安全的输出处理
///
/// 处理跨 chunk 的 UTF-8 多字节字符截断问题。
/// 如果 chunk 末尾是不完整的 UTF-8 序列，将其保留到下一次 read。
/// Windows PowerShell 5.1 在中文系统上可能输出 GBK/GB2312 字节，因此 UTF-8
/// 严格解码失败时回退到 GBK，避免中文直接变成 replacement characters。
fn utf8_safe_process(buf: &[u8], carry: &mut Vec<u8>) -> Option<String> {
    let mut combined = Vec::with_capacity(carry.len() + buf.len());
    combined.extend_from_slice(carry);
    combined.extend_from_slice(buf);
    carry.clear();

    if combined.is_empty() {
        return None;
    }

    match std::str::from_utf8(&combined) {
        Ok(output) => Some(output.to_string()),
        Err(error) if error.error_len().is_none() => {
            let valid_end = error.valid_up_to();
            carry.extend_from_slice(&combined[valid_end..]);
            if valid_end == 0 {
                return None;
            }

            Some(decode_terminal_output(&combined[..valid_end]))
        }
        Err(_) => Some(decode_terminal_output(&combined)),
    }
}

fn decode_terminal_output(bytes: &[u8]) -> String {
    if let Ok(output) = std::str::from_utf8(bytes) {
        return output.to_string();
    }

    let (decoded, _, _) = encoding_rs::GBK.decode(bytes);
    decoded.into_owned()
}

fn normalize_prompt_text(data: &str) -> String {
    strip_ansi(&data.replace("\r\n", "\n").replace('\r', "\n"))
}

fn looks_like_ssh_password_prompt(prompt: &str) -> bool {
    let lower = prompt.to_ascii_lowercase();
    !lower.contains("passphrase") && (lower.ends_with("password:") || lower.ends_with("password: "))
}

fn ssh_password_response(password: &str) -> Vec<u8> {
    format!("{password}\r").into_bytes()
}

fn current_epoch_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// 两条旁路存储（OSC 徽章 / 资源策略）各自一参：与 history_repo 同款豁免，
// 合成结构体只会把 8 个 clone 点改成 8 个 struct 字面量，可读性不升反降。
#[allow(clippy::too_many_arguments)]
fn build_session_status_info(
    session_id: String,
    status: SessionStatus,
    last_output_at: u64,
    pid: Option<u32>,
    exit_code: Option<i32>,
    state_machine: Option<&Arc<crate::services::SessionStateMachine>>,
    osc_store: Option<&parking_lot::RwLock<HashMap<String, OscProgressEntry>>>,
    policy_store: Option<&parking_lot::RwLock<HashMap<String, ResourcePolicyStatus>>>,
    memory_store: Option<&parking_lot::RwLock<HashMap<String, JobMemoryWarning>>>,
    runtime_kind: Option<&str>,
    wsl_distro: Option<&str>,
) -> SessionStatusInfo {
    let resource_policy = policy_store.and_then(|store| store.read().get(&session_id).cloned());
    let job_memory_warning = memory_store.and_then(|store| store.read().get(&session_id).copied());
    let snapshot = state_machine.and_then(|sm| sm.snapshot(&session_id));
    let effective_status = state_machine
        .map(|sm| sm.status_for_query(&session_id, status, last_output_at))
        .unwrap_or(status);
    let stale_busy_fallback = status.is_busy() && effective_status == SessionStatus::Idle;
    // F5：OSC 9;4 徽章注入（含 TTL 衰减）。独立于 effective_status，只叠加视觉。
    let osc_progress =
        osc_store.and_then(|store| resolve_osc_progress(store, &session_id, Instant::now()));
    SessionStatusInfo {
        session_id,
        status: effective_status,
        last_output_at,
        pid,
        exit_code,
        current_tool_name: if stale_busy_fallback {
            None
        } else {
            snapshot
                .as_ref()
                .and_then(|entry| entry.current_tool_name.clone())
        },
        current_tool_use_id: if stale_busy_fallback {
            None
        } else {
            snapshot
                .as_ref()
                .and_then(|entry| entry.current_tool_use_id.clone())
        },
        current_tool_summary: if stale_busy_fallback {
            None
        } else {
            snapshot
                .as_ref()
                .and_then(|entry| entry.current_tool_summary.clone())
        },
        updated_at: snapshot
            .as_ref()
            .map(|entry| entry.updated_at)
            .unwrap_or(last_output_at),
        osc_progress,
        resource_policy,
        job_memory_warning,
        runtime_kind: runtime_kind.map(str::to_string),
        wsl_distro: wsl_distro.map(str::to_string),
        heavy_queue: None,
    }
}

fn should_apply_pty_status_fallback(hook_active: bool, current: SessionStatus) -> bool {
    !hook_active && !matches!(current, SessionStatus::Exited | SessionStatus::Error)
}

/// hook Idle 保护的持续输出释放阈值：连续输出（相邻 chunk 间隔 < `IDLE_OUTPUT_GAP`）
/// 累计超过该时长，视为会话确实在跑（例如 shell 标签里 agent 退出后跑起了 build），
/// 清掉 hook 时间戳回到 PTY 推断。聚焦 / resize 重绘是单次突发，远到不了这个时长。
const IDLE_SUSTAINED_OUTPUT_RELEASE: Duration = Duration::from_secs(4);
const IDLE_OUTPUT_GAP: Duration = Duration::from_secs(1);

/// 只看输出时间、不看文本的连续输出计时（见 `release_hook_idle_on_sustained_output`）。
#[derive(Debug, Default)]
struct IdleOutputStreak {
    started_at: Option<Instant>,
    last_at: Option<Instant>,
}

impl IdleOutputStreak {
    /// 记录一个输出 chunk，返回当前这段连续输出已持续的时长。
    fn observe(&mut self, now: Instant) -> Duration {
        let continues = self
            .last_at
            .is_some_and(|last| now.saturating_duration_since(last) < IDLE_OUTPUT_GAP);
        if !continues {
            self.started_at = Some(now);
        }
        self.last_at = Some(now);
        self.started_at
            .map_or(Duration::ZERO, |start| now.saturating_duration_since(start))
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

/// hook Idle 结构化保护的第二条释放规则（第一条是用户提交输入，见 `note_user_input`）：
/// Idle 且有 hook 时间戳期间，持续输出超过 `IDLE_SUSTAINED_OUTPUT_RELEASE` 即清时间戳。
/// 不看文本，只看输出节奏，避免保护无上限地压住真实运行。返回是否发生了释放。
fn release_hook_idle_on_sustained_output(
    status: &Mutex<SessionStatus>,
    hook_updated_at: &Mutex<Option<Instant>>,
    streak: &mut IdleOutputStreak,
    now: Instant,
) -> bool {
    // 与 update_pty_status / apply_hook_status 同样的加锁顺序：先 status 后 hook。
    let current = status.lock().unwrap_or_else(|e| e.into_inner());
    let mut hook = hook_updated_at.lock().unwrap_or_else(|e| e.into_inner());
    if *current != SessionStatus::Idle || hook.is_none() {
        streak.reset();
        return false;
    }
    if streak.observe(now) < IDLE_SUSTAINED_OUTPUT_RELEASE {
        return false;
    }
    *hook = None;
    streak.reset();
    true
}

/// 查询侧把 legacy Active 降级为 Idle 的静默时长（`get_all_status` / `get_session_status`
/// 的 8s 规则）。读线程用同一口径判断会话「此刻看起来是否静止」。
const LEGACY_ACTIVE_DECAY_SECS: u64 = 8;
/// 多久内有过用户输入，就把随后的输出算作用户触发（提交 prompt、跑命令）。
const UNSOLICITED_INPUT_WINDOW: Duration = Duration::from_secs(30);

/// 无人触发的输出不能把静止会话推成忙碌。
///
/// 空闲的 TUI 会在没有任何用户输入时自己重绘：resize、`?1004` 焦点上报、布局切换后的
/// 窗口尺寸变化，以及 Claude 的 recap / 更新提示。Claude 空闲画面最后一行是
/// `⏵⏵ bypass permissions on …` 这类底栏，推断成 Active，查询侧 8s 后才降级——
/// 表现为任务视图里空闲会话「运行中 · 刚刚」跳进跳出。
///
/// hook 结构化 Idle（见 `update_pty_status`）只保护走完过一轮的会话；刚恢复（resume）
/// 还没跑过一轮的会话只有 SessionStart，状态机 Initializing→Initializing 不产生跃迁，
/// 不会回写 daemon，hook_updated_at 恒为 None，完全落在纯 PTY 推断上。
///
/// 规则：会话静止（非忙碌，或 legacy Active 已超过降级时长）、最近没有用户输入、
/// 输出又推断为忙碌时，保持原状态（legacy Active 落成 Idle）；连续输出超过
/// `IDLE_SUSTAINED_OUTPUT_RELEASE` 才放行——与 hook Idle 释放同口径，真在跑的
/// 无 hook 进程（shell 里跑起的 build）仍会被识别。用户输入后的输出不受影响。
fn gate_unsolicited_busy(
    current: SessionStatus,
    inferred: SessionStatus,
    since_prev_output: Duration,
    input_recent: bool,
    streak: &mut IdleOutputStreak,
    now: Instant,
) -> SessionStatus {
    let quiescent = match current {
        SessionStatus::Active => since_prev_output.as_secs() > LEGACY_ACTIVE_DECAY_SECS,
        SessionStatus::Exited | SessionStatus::Error => false,
        other => !other.is_busy(),
    };
    if !inferred.is_busy() || input_recent || !quiescent {
        streak.reset();
        return inferred;
    }
    if streak.observe(now) >= IDLE_SUSTAINED_OUTPUT_RELEASE {
        streak.reset();
        return inferred;
    }
    if current == SessionStatus::Active {
        SessionStatus::Idle
    } else {
        current
    }
}

fn update_pty_status(
    status: &Mutex<SessionStatus>,
    hook_updated_at: &Mutex<Option<Instant>>,
    hook_active: bool,
    inferred: SessionStatus,
    now: Instant,
) -> (SessionStatus, bool) {
    // Match apply_hook_status's lock order so a concurrent hook cannot be
    // overwritten after this reader checked an obsolete freshness timestamp.
    let mut current = status.lock().unwrap_or_else(|e| e.into_inner());
    let last_remote_hook = *hook_updated_at.lock().unwrap_or_else(|e| e.into_inner());
    // Permission dialogs have no periodic hook heartbeat. A structured wait remains
    // authoritative until the next hook or explicit input; spinner output is not a reply.
    let structured_wait = *current == SessionStatus::WaitingInput && last_remote_hook.is_some();
    // hook 上报的 Idle 同样是结构化状态：空闲会话没有心跳，聚焦（`?1004` 焦点上报）、
    // resize 等都会让 TUI 重绘一帧，最后一行是输入框边框就被推成 Active，表现为
    // 「点一下空闲面板就变运行中」。离开 Idle 只能靠下一个 hook（PromptBefore 等），
    // 或两条释放规则：用户输入含回车（`note_user_input`），或持续输出超过约 4 秒
    // （`release_hook_idle_on_sustained_output`）——两者都清掉 hook 时间戳恢复 PTY 推断。
    // 强等待推断（审批文案 / `[Y/n]`）也不放行：有 hook 的 CLI 审批走 Notification hook，
    // 回合已结束的 Idle 画面里能匹配到的只会是历史文本被重绘。
    // HTTP（apply_hook_status）与 OSC（状态机 listener / daemon fallback）两路都会写
    // hook_updated_at，没有 hook 的 CLI 它恒为 None，纯 PTY 推断行为不变。
    let structured_idle = *current == SessionStatus::Idle && last_remote_hook.is_some();
    let recent_remote_hook = last_remote_hook
        .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(30));
    let hook_active = hook_active || recent_remote_hook || structured_wait || structured_idle;
    if should_apply_pty_status_fallback(hook_active, *current) {
        *current = inferred;
    }
    (*current, hook_active)
}

fn append_ssh_session_options(args: &mut Vec<String>) {
    for option in [
        "ConnectTimeout=10",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=2",
        "TCPKeepAlive=yes",
    ] {
        args.push("-o".to_string());
        args.push(option.to_string());
    }
}

/// 会话数据目录环境变量：hook（`cc-panes-paths::DataDirResolver` 的第一优先级）与
/// cc-panes-ctl 都读它。不下发时 hook 只能按构建类型猜 `~/.cc-panes[-dev]`，用户在设置里
/// 自定义了数据目录（`CCPANES_CONFIG_DIR`）就对不上。
pub(crate) const SESSION_DATA_DIR_ENV_KEY: &str = "CC_PANES_DATA_DIR";

/// WSLENV 条目：`/p` 让 WSL 把 Windows 路径翻成 `/mnt/...` 形式。
const SESSION_DATA_DIR_WSLENV_ENTRY: &str = "CC_PANES_DATA_DIR/p";

/// 把当前实例实际使用的数据目录下发给会话。
///
/// - SSH：远端看不到本机目录，不下发（与 `CC_PANES_PLANS_DIR` 同口径）。
/// - WSL：同时写进 WSLENV（带 `/p`）。合并逻辑与 `wsl_codex::forward_wsl_env_vars`
///   一致：保留既有条目、同键去重、追加。create_session 后面那段统一的 WSLENV 拼接
///   会把这里已有的 WSLENV 当 `existing` 前缀保留。
pub(crate) fn apply_session_data_dir_env(
    env_vars: &mut HashMap<String, String>,
    data_dir: &Path,
    runtime: crate::utils::PerfEnvRuntime,
) {
    use crate::utils::PerfEnvRuntime;
    if runtime == PerfEnvRuntime::Ssh {
        return;
    }
    env_vars.insert(
        SESSION_DATA_DIR_ENV_KEY.to_string(),
        data_dir.to_string_lossy().into_owned(),
    );
    if runtime != PerfEnvRuntime::Wsl {
        return;
    }
    let mut entries = env_vars
        .get("WSLENV")
        .map(|value| {
            value
                .split(':')
                .filter(|entry| !entry.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    entries.retain(|entry| entry.split('/').next() != Some(SESSION_DATA_DIR_ENV_KEY));
    entries.push(SESSION_DATA_DIR_WSLENV_ENTRY.to_string());
    env_vars.insert("WSLENV".to_string(), entries.join(":"));
}

impl TerminalService {
    pub fn new(
        settings_service: Arc<SettingsService>,
        provider_service: Arc<ProviderService>,
        app_paths: Arc<AppPaths>,
        cli_registry: Arc<CliToolRegistry>,
        project_cli_hooks_service: Arc<ProjectCliHooksService>,
        ssh_credential_service: Arc<SshCredentialService>,
    ) -> Self {
        let ssh_connection_service = Arc::new(SshConnectionService::new(
            ssh_credential_service.clone(),
            app_paths.data_dir().join("ssh-known-hosts"),
        ));
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            active_launches: Mutex::new(HashSet::new()),
            cancelled_launches: Mutex::new(HashMap::new()),
            dead_buffers: Arc::new(Mutex::new(HashMap::new())),
            cold_replay_suppressed: Arc::new(Mutex::new(HashMap::new())),
            settings_service,
            provider_service,
            notifier: parking_lot::RwLock::new(None),
            emitter: parking_lot::RwLock::new(None),
            app_paths,
            orchestrator_info: Mutex::new(None),
            state_machine: Arc::new(Mutex::new(None)),
            spec_service: Mutex::new(None),
            cli_registry,
            project_cli_hooks_service,
            ssh_credential_service,
            ssh_connection_service,
            shared_mcp_service: parking_lot::RwLock::new(None),
            shared_mcp_url_override: parking_lot::RwLock::new(None),
            sidecar_resource_dir: parking_lot::RwLock::new(None),
            launch_profile_service: parking_lot::RwLock::new(None),
            workspace_service: parking_lot::RwLock::new(None),
            input_mutexes: Arc::new(Mutex::new(HashMap::new())),
            osc_progress_store: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            resource_policy_store: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            job_memory_warning_store: Arc::new(parking_lot::RwLock::new(HashMap::new())),
        }
    }

    pub fn ssh_connection_service(&self) -> Arc<SshConnectionService> {
        self.ssh_connection_service.clone()
    }

    /// Set event emitter (called during setup when AppHandle is available)
    pub fn set_emitter(&self, emitter: Arc<dyn EventEmitter>) {
        *self.emitter.write() = Some(emitter);
    }

    /// Set session notifier (called during setup when AppHandle is available)
    pub fn set_notifier(&self, notifier: Arc<dyn SessionNotifier>) {
        *self.notifier.write() = Some(notifier);
    }

    /// 设置 Spec 服务（用于终端启动时自动注入 active spec prompt）
    pub fn set_spec_service(&self, spec_service: Arc<SpecService>) {
        if let Ok(mut svc) = self.spec_service.lock() {
            *svc = Some(spec_service);
        }
    }

    /// 设置共享 MCP 服务引用（setup 阶段调用）
    pub fn set_shared_mcp_service(&self, service: Arc<crate::services::SharedMcpService>) {
        *self.shared_mcp_service.write() = Some(service);
        info!("[terminal] SharedMcpService injected");
    }

    /// 设置 daemon control 通道推送的共享 MCP running URL 覆盖表。
    /// `None` 表示清除推送状态并回落到本进程 SharedMcpService 的运行时状态。
    pub fn set_shared_mcp_url_override(&self, urls: Option<HashMap<String, String>>) {
        let description = match urls.as_ref() {
            Some(urls) => format!("{} running server(s)", urls.len()),
            None => "no override".to_string(),
        };
        *self.shared_mcp_url_override.write() = urls;
        info!("[terminal] Shared MCP URL override updated: {description}");
    }

    #[cfg(test)]
    pub(crate) fn shared_mcp_url_override_for_test(&self) -> Option<HashMap<String, String>> {
        self.shared_mcp_url_override.read().clone()
    }

    fn resolve_effective_shared_mcp_urls(
        &self,
        shared_mcp_service: Option<&crate::services::SharedMcpService>,
        launch_profile_id: Option<&str>,
        resolved_workspace: Option<&crate::models::Workspace>,
        cli_tool: CliTool,
        runtime_kind: &str,
        effective_skip_mcp: bool,
    ) -> HashMap<String, String> {
        if effective_skip_mcp {
            return HashMap::new();
        }

        // daemon 模式下 running map 恒空（server 子进程归 app 所有），
        // 真值由 control 通道推送。override 存在即优先；None 才回落原路径。
        let shared_mcp_urls = match self.shared_mcp_url_override.read().clone() {
            Some(pushed) => pushed,
            None => shared_mcp_service
                .map(|svc| svc.get_running_servers_urls())
                .unwrap_or_default(),
        };
        self.launch_profile_service
            .read()
            .as_ref()
            .map(|svc| {
                svc.resolve_shared_mcp_urls_for_profile(
                    launch_profile_id,
                    resolved_workspace,
                    Some(cli_tool.as_id()),
                    Some(runtime_kind),
                    shared_mcp_urls.clone(),
                )
            })
            .unwrap_or(shared_mcp_urls)
    }

    pub fn set_sidecar_resource_dir(&self, resource_dir: PathBuf) {
        *self.sidecar_resource_dir.write() = Some(resource_dir);
    }

    /// 本服务的资源目录；daemon 进程里没人调 `set_sidecar_resource_dir`，退回 app 经创建
    /// 请求带过来的进程级值（`sidecar_resource::process_resource_dir`）。
    fn effective_sidecar_resource_dir(&self) -> Option<PathBuf> {
        self.sidecar_resource_dir
            .read()
            .clone()
            .or_else(super::sidecar_resource::process_resource_dir)
    }

    /// 资源库技能原生挂载（docs/109 第 2 批 D）。不可挂载（规则见
    /// `library_skill_sets::library_skills_mountable`）或物化失败时返回 `None`，
    /// 调用方据此把技能内联进提示词。
    fn library_skill_mount(
        &self,
        cli_tool: CliTool,
        runtime_kind: &str,
        profile: Option<&LaunchProfile>,
    ) -> Option<crate::services::library_skill_sets::LibrarySkillMount> {
        use crate::services::library_skill_sets::{library_mount_dir, library_skills_mountable};
        let injection = self.cli_registry.get(cli_tool.as_id())?.injection_profile();
        if !library_skills_mountable(&injection, runtime_kind) {
            return None;
        }
        let selected = self
            .launch_profile_service
            .read()
            .as_ref()
            .map(|svc| svc.session_library_skills(profile))
            .unwrap_or_default();
        if selected.is_empty() {
            return None;
        }
        library_mount_dir(&self.app_paths.skills_dir(), &selected)
    }

    fn portable_bundled_skill_prompt(
        &self,
        cli_tool: CliTool,
        runtime_kind: &str,
        profile: Option<&LaunchProfile>,
        ccpanes_mcp_available: bool,
    ) -> Option<String> {
        if !uses_portable_skill_session_prompt_fallback(&self.cli_registry, cli_tool, runtime_kind)
        {
            return None;
        }
        let skill_names = LaunchProfileService::bundled_skill_names_for_session_prompt(profile);
        if skill_names.is_empty() {
            return None;
        }
        let templates_dir = self.effective_sidecar_resource_dir().map(|resource_dir| {
            resource_dir
                .join("resources")
                .join("claude-bundle")
                .join("default-skills")
        })?;
        if !templates_dir.join("manifest.json").is_file() {
            debug!(
                path = %templates_dir.display(),
                "portable bundled Skill session fallback unavailable: manifest is missing"
            );
            return None;
        }
        let adapter_supports_mcp = self
            .cli_registry
            .get(cli_tool.as_id())
            .is_some_and(|adapter| adapter.capabilities().supports_mcp);
        DefaultSkillService::new(templates_dir)
            .portable_session_prompt(&skill_names, ccpanes_mcp_available && adapter_supports_mcp)
    }

    /// Publish only explicitly Pi-compatible bundled Skills into a managed
    /// launch's isolated Pi state. Native Pi continues to use its own global
    /// agent root and is handled by startup-wide skill publication instead.
    fn inject_managed_pi_skills(&self, agent_root: &Path) {
        let templates_dir = self.effective_sidecar_resource_dir().map(|resource_dir| {
            resource_dir
                .join("resources")
                .join("claude-bundle")
                .join("default-skills")
        });
        let Some(templates_dir) = templates_dir else {
            warn!("managed Pi skill injection skipped because bundled resources are unavailable");
            return;
        };
        if !templates_dir.join("manifest.json").is_file() {
            warn!(
                path = %templates_dir.display(),
                "managed Pi skill injection skipped because the bundled manifest is missing"
            );
            return;
        }
        DefaultSkillService::new(templates_dir)
            .inject_pi_skills_to_agent_root(agent_root, env!("CARGO_PKG_VERSION"));
    }

    pub fn set_launch_profile_service(&self, service: Arc<LaunchProfileService>) {
        *self.launch_profile_service.write() = Some(service);
        info!("[terminal] LaunchProfileService injected");
    }

    pub fn set_workspace_service(&self, service: Arc<WorkspaceService>) {
        *self.workspace_service.write() = Some(service);
        info!("[terminal] WorkspaceService injected");
    }

    /// Resolve a local Pi RPC launch through the same profile/provider path as
    /// a terminal launch, without creating a PTY-backed terminal session.
    ///
    /// The caller starts the returned process through [`PiRpcService`]. An
    /// initial prompt is deliberately not included in the command line: the
    /// RPC owner must submit it after start via Pi's JSONL `prompt` command so
    /// the response id and subsequent events remain observable.
    pub fn build_pi_rpc_launch_spec(
        &self,
        request: &CreateSessionRequest,
    ) -> AppResult<PiRpcLaunchSpec> {
        let cli_tool = request.effective_cli_tool();
        if cli_tool != CliTool::Pi {
            return Err(AppError::coded(
                "PI_RPC_TOOL_REQUIRED",
                "Pi RPC launch requires cliTool 'pi'",
            ));
        }
        if request.ssh.is_some() || request.wsl.is_some() {
            return Err(AppError::coded(
                "PI_RPC_LOCAL_ONLY",
                "Pi RPC is currently available only for local launches",
            ));
        }

        validate_launch_cwd(
            &request.project_path,
            request
                .launch_cwd
                .as_deref()
                .or(request.workspace_path.as_deref()),
            LaunchRuntime::Local,
        )?;

        let resolved_workspace = request.workspace_name.as_deref().and_then(|name| {
            self.workspace_service
                .read()
                .as_ref()
                .and_then(|service| service.get_workspace(name).ok())
        });
        let (resolved_profile, _) = self
            .launch_profile_service
            .read()
            .as_ref()
            .map(|service| {
                service.resolve_launch_profile_with_diagnostic(
                    request.launch_profile_id.as_deref(),
                    resolved_workspace.as_ref(),
                    None,
                    Some(cli_tool.as_id()),
                    Some("local"),
                )
            })
            .unwrap_or((None, None));
        let profile_provider_id = resolved_profile
            .as_ref()
            .and_then(|profile| profile.provider_id.as_deref());
        let profile_model_id = resolved_profile
            .as_ref()
            .and_then(|profile| profile.model_id.as_deref());
        let mut adapter_options = resolved_profile
            .as_ref()
            .map(|profile| profile.adapter_options.clone())
            .unwrap_or_default();
        if let Some(request_options) = request.adapter_options.as_ref() {
            for (key, value) in request_options {
                adapter_options.insert(key.clone(), value.clone());
            }
        }

        let pi_options =
            PiAdapterOptions::from_adapter_options(&adapter_options).map_err(|error| {
                AppError::coded(
                    "PI_OPTIONS_INVALID",
                    format!("Invalid Pi launch options: {error}"),
                )
            })?;
        if pi_options.transport != PiTransport::Rpc {
            return Err(AppError::coded(
                "PI_RPC_TRANSPORT_REQUIRED",
                "Pi RPC launch requires adapter option piTransport='rpc'",
            ));
        }

        let workspace_provider_id = resolved_workspace
            .as_ref()
            .and_then(|workspace| workspace.provider_id.as_deref());
        let default_provider_id = self
            .provider_service
            .get_default_provider_id(cli_tool.as_id());
        let providers = self.provider_service.list_providers();
        let provider_plan = resolve_provider_plan(
            ProviderResolutionInput {
                cli_tool,
                selection: request.provider_selection,
                requested_provider_id: request.provider_id.as_deref(),
                requested_model_id: request.model_id.as_deref(),
                profile_provider_id,
                profile_model_id,
                workspace_provider_id,
                requested_account_id: request.provider_account_id.as_deref(),
                profile_account_id: resolved_profile
                    .as_ref()
                    .and_then(|profile| profile.provider_account_id.as_deref()),
                workspace_account_id: resolved_workspace
                    .as_ref()
                    .and_then(|workspace| workspace.provider_account_id.as_deref()),
                default_provider_id: default_provider_id.as_deref(),
                adapter_options: Some(&adapter_options),
            },
            &providers,
            &self.cli_registry,
        )?;
        let provider_launch_env = self
            .resolve_provider_launch_env(&provider_plan, cli_tool)
            .map_err(AppError::from)?;
        provider_plan.apply_model_adapter_defaults(&mut adapter_options);
        if let Some(model_id) = provider_plan.model_id.as_ref() {
            adapter_options.insert(
                "__ccpanesModelId".to_string(),
                serde_json::Value::String(model_id.clone()),
            );
        } else {
            adapter_options.remove("__ccpanesModelId");
        }
        validate_provider_runtime(&provider_plan, LaunchRuntime::Local, cli_tool)?;
        crate::services::relay_gateway_probe::ensure_relay_gateway_reachable(
            &provider_plan,
            LaunchRuntime::Local,
        )?;

        let adapter = self.cli_registry.get(cli_tool.as_id()).ok_or_else(|| {
            AppError::coded(
                "PI_RPC_ADAPTER_UNAVAILABLE",
                "Pi RPC adapter is not registered",
            )
        })?;
        if !adapter.capabilities().supports_rpc {
            return Err(AppError::coded(
                "PI_RPC_UNSUPPORTED",
                "The registered Pi adapter does not support RPC mode",
            ));
        }

        let mut env = self.settings_service.get_proxy_env_vars();
        // Pi RPC 子进程也是本机构建/搜索的发起方：同一套并行度环境，同一条不覆盖规则。
        let rpc_perf_plan = crate::utils::build_perf_env(
            &self.settings_service.get_settings().performance,
            crate::models::performance_settings::logical_cores(),
            self.app_paths.data_dir(),
            crate::utils::PerfEnvRuntime::Local,
        );
        crate::utils::apply_perf_env(&mut env, &rpc_perf_plan);
        if let Some(extra_env) = request.extra_env.as_ref() {
            for (key, value) in extra_env {
                if Self::is_valid_env_key(key) {
                    env.insert(key.clone(), value.clone());
                } else {
                    warn!("Skipping runner env var with invalid key: {}", key);
                }
            }
        }
        if provider_plan.mode == ProviderMode::Managed {
            Self::clear_managed_pi_environment(&mut env, CliTool::Pi);
        }

        // Pi's adapter owns the exact provider environment. The generic
        // Provider map uses different variables for some providers (notably
        // CODEX_API_KEY for OpenAI), so adding it here would retain unrelated
        // credentials alongside Pi's documented environment variables.
        env.insert(
            "CC_PANES_CLI_TOOL".to_string(),
            cli_tool.as_id().to_string(),
        );
        env.insert("CC_PANES_RUNTIME_KIND".to_string(), "local".to_string());
        env.insert(
            "CC_PANES_PROJECT_PATH".to_string(),
            request.project_path.clone(),
        );
        // Pi RPC 会话也是本机会话：与 PTY 路径同样下发数据目录。
        apply_session_data_dir_env(
            &mut env,
            self.app_paths.data_dir(),
            crate::utils::PerfEnvRuntime::Local,
        );
        if let Some(launch_id) = request
            .launch_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
        {
            env.insert("CC_PANES_LAUNCH_ID".to_string(), launch_id.to_string());
        }
        if let Some(workspace_name) = resolved_workspace
            .as_ref()
            .map(|workspace| workspace.name.as_str())
            .or(request.workspace_name.as_deref())
            .filter(|name| !name.trim().is_empty())
        {
            env.insert(
                "CC_PANES_WORKSPACE_NAME".to_string(),
                workspace_name.to_string(),
            );
        }
        if let Some(workspace_path) = resolved_workspace
            .as_ref()
            .and_then(|workspace| workspace.path.as_deref())
            .filter(|path| !path.trim().is_empty())
        {
            env.insert(
                "CC_PANES_WORKSPACE_PATH".to_string(),
                workspace_path.to_string(),
            );
        }

        let resume_id = request.resume_id.as_deref().filter(|id| {
            let trimmed = id.trim();
            !trimmed.is_empty() && trimmed != "new"
        });
        let profile_skill_prompt =
            self.launch_profile_service
                .read()
                .as_ref()
                .and_then(|service| {
                    service.session_skill_prompt_for_profile(resolved_profile.as_ref())
                });
        let append_system_prompt =
            merge_session_prompts([request.append_system_prompt.clone(), profile_skill_prompt]);
        let rpc_launch_session_id = request
            .launch_id
            .clone()
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| format!("pi-rpc-{}", Uuid::new_v4()));
        let context = CliAdapterContext {
            // Pi does not consume the CC-Panes session id as an argument. This
            // id only keeps adapter diagnostics distinct before PiRpcService
            // creates its own RPC-session id.
            session_id: rpc_launch_session_id.clone(),
            project_path: request.project_path.clone(),
            workspace_path: request.workspace_path.clone(),
            provider: provider_plan
                .provider
                .clone()
                .map(|provider| to_cli_provider(provider, &provider_launch_env)),
            executable_override: self
                .settings_service
                .get_settings()
                .cli_launchers
                .command_for(cli_tool.as_id())
                .map(str::to_string),
            adapter_options,
            resume_id: resume_id.map(str::to_string),
            issued_session_id: None,
            skip_mcp: true,
            skip_ccpanes_mcp: true,
            // Pi's project trust is controlled by piProjectTrust, not the
            // generic terminal YOLO setting.
            yolo_mode: false,
            append_system_prompt,
            initial_prompt: None,
            orchestrator_port: None,
            orchestrator_token: None,
            launch_id: request.launch_id.clone(),
            data_dir: self.app_paths.data_dir().to_path_buf(),
            shared_mcp_urls: HashMap::new(),
            shared_mcp_stdio: Default::default(),
            shared_mcp_remote: Default::default(),
            hub_covered_mcp_servers: Vec::new(),
            allowed_mcp_server_ids: Vec::new(),
            disable_unlisted_mcp_servers: true,
            skill_mount_paths: Vec::new(),
            workspace_mcp_servers: Default::default(),
        };
        let mut result = adapter.build_command(&context).map_err(AppError::from)?;
        if provider_plan.mode == ProviderMode::Managed {
            if let Some(agent_root) = result
                .env_inject
                .get(cc_cli_adapters::PI_CODING_AGENT_DIR_ENV)
            {
                self.inject_managed_pi_skills(Path::new(agent_root));
            } else {
                warn!("managed Pi RPC launch did not provide an isolated agent root");
            }
        }
        if provider_plan.mode == ProviderMode::Managed {
            result.env_remove.extend(
                managed_provider_conflict_env_keys(cli_tool)
                    .iter()
                    .map(|key| (*key).to_string()),
            );
            result.env_remove.sort();
            result.env_remove.dedup();
        }
        // Adapter-injected values (the selected Pi Provider credentials) have
        // the final precedence, just like the PTY launch path.
        env.extend(result.env_inject);
        // 用户填的环境变量（供应商 + 账号两层）优先于自动生成的。
        env.extend(provider_launch_env.custom_env_map());

        let cwd = request
            .launch_cwd
            .as_deref()
            .or(request.workspace_path.as_deref())
            .unwrap_or(request.project_path.as_str())
            .to_string();
        Ok(PiRpcLaunchSpec {
            command: result.command,
            args: result.args,
            cwd,
            env,
            env_remove: result.env_remove,
            managed_state_cleanup: (provider_plan.mode == ProviderMode::Managed).then(|| {
                PiManagedStateCleanup::new(
                    self.app_paths.data_dir().to_path_buf(),
                    rpc_launch_session_id.clone(),
                )
            }),
        })
    }

    /// 托管模式下解析这次启动的供应商环境变量；原生模式返回空。
    /// 密钥读不到时返回带错误码的错误，不会带着空密钥启动。
    fn resolve_provider_launch_env(
        &self,
        plan: &ResolvedProviderPlan,
        cli_tool: CliTool,
    ) -> Result<ProviderLaunchEnv> {
        match plan.provider.as_ref() {
            Some(provider) => self.provider_service.resolve_launch_env_with(
                provider,
                plan.account_id.as_deref(),
                cli_tool.as_id(),
                crate::services::LaunchEnvOptions::from_privacy(
                    &self.settings_service.get_settings().privacy,
                ),
            ),
            None => Ok(ProviderLaunchEnv::default()),
        }
    }

    /// 这次启动会用到的钥匙串条目（条目名 → 明文），不创建会话。
    ///
    /// 桌面主程序在把创建请求发给 daemon 之前调用它，把读出的密钥推给 daemon 的内存
    /// （和 SSH 密码同一条路）：daemon 是另一个可执行文件，自己读钥匙串会弹系统授权框。
    /// 解析规则与 `create_session` 完全一致（请求 → 运行配置 → 工作空间 → 默认）。
    ///
    /// 返回 `None` = 这次不是托管启动（原生模式，或配置有错——真正的错误留给创建流程去报）；
    /// `Some(entries)` = 托管启动，`entries` 可能为空（登录账号、文件回退都不需要推）。
    pub fn launch_provider_secret_entries(
        &self,
        request: &CreateSessionRequest,
    ) -> Result<Option<HashMap<String, String>>> {
        let Some(plan) = self.resolve_request_provider_plan(request) else {
            return Ok(None);
        };
        match plan.provider.as_ref() {
            Some(provider) => self
                .provider_service
                .launch_secret_entries(provider, plan.account_id.as_deref())
                .map(Some),
            None => Ok(None),
        }
    }

    /// 按创建请求解析供应商计划（请求 → 运行配置 → 工作空间 → 默认），不读钥匙串、不建会话。
    /// 配置有错时返回 `None`（真正的错误留给创建流程去报）。
    fn resolve_request_provider_plan(
        &self,
        request: &CreateSessionRequest,
    ) -> Option<ResolvedProviderPlan> {
        let cli_tool = request.effective_cli_tool();
        let runtime_kind = if request.ssh.is_some() {
            "ssh"
        } else if request.wsl.is_some() {
            "wsl"
        } else {
            "local"
        };
        let workspace = request.workspace_name.as_deref().and_then(|name| {
            self.workspace_service
                .read()
                .as_ref()
                .and_then(|service| service.get_workspace(name).ok())
        });
        let profile = self
            .launch_profile_service
            .read()
            .as_ref()
            .and_then(|service| {
                service
                    .resolve_launch_profile_with_diagnostic(
                        request.launch_profile_id.as_deref(),
                        workspace.as_ref(),
                        None,
                        Some(cli_tool.as_id()),
                        Some(runtime_kind),
                    )
                    .0
            });
        let mut adapter_options = profile
            .as_ref()
            .map(|profile| profile.adapter_options.clone())
            .unwrap_or_default();
        if let Some(request_options) = request.adapter_options.as_ref() {
            adapter_options.extend(request_options.clone());
        }
        let default_provider_id = self
            .provider_service
            .get_default_provider_id(cli_tool.as_id());
        let providers = self.provider_service.list_providers();
        let Ok(plan) = resolve_provider_plan(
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
                    .as_ref()
                    .and_then(|workspace| workspace.provider_id.as_deref()),
                requested_account_id: request.provider_account_id.as_deref(),
                profile_account_id: profile
                    .as_ref()
                    .and_then(|profile| profile.provider_account_id.as_deref()),
                workspace_account_id: workspace
                    .as_ref()
                    .and_then(|workspace| workspace.provider_account_id.as_deref()),
                default_provider_id: default_provider_id.as_deref(),
                adapter_options: Some(&adapter_options),
            },
            &providers,
            &self.cli_registry,
        ) else {
            return None;
        };
        Some(plan)
    }

    /// 本服务解析启动环境变量时用的供应商密钥存储（daemon 用它接收主程序推来的值）。
    pub fn provider_secret_store(&self) -> Arc<crate::services::ProviderSecretStore> {
        self.provider_service.secret_store().clone()
    }

    fn prepare_ssh_auth_runtime(
        &self,
        ssh: Option<&SshConnectionInfo>,
    ) -> Result<Option<Arc<Mutex<SshAuthRuntime>>>> {
        let Some(ssh) = ssh else {
            return Ok(None);
        };

        let Some(machine_id) = ssh.machine_id.as_deref() else {
            return Ok(None);
        };

        if ssh.auth_method != Some(crate::models::AuthMethod::Password) {
            return Ok(None);
        }

        match self
            .ssh_credential_service
            .load_connection_password(machine_id)
        {
            Ok(Some(saved_password)) => Ok(Some(Arc::new(Mutex::new(SshAuthRuntime {
                prompt_buffer: String::new(),
                saved_password,
                auto_response_sent: false,
            })))),
            Ok(None) => Ok(None),
            Err(error) => {
                warn!(
                    machine_id = %machine_id,
                    error = %error,
                    "Failed to load stored SSH password; falling back to manual prompt"
                );
                Ok(None)
            }
        }
    }

    /// 创建新的终端会话
    #[allow(clippy::too_many_arguments)]
    pub fn create_session(
        &self,
        launch_id: Option<&str>,
        project_path: &str,
        cols: u16,
        rows: u16,
        workspace_name: Option<&str>,
        provider_id: Option<&str>,
        model_id: Option<&str>,
        provider_selection: LaunchProviderSelection,
        launch_profile_id: Option<&str>,
        workspace_path: Option<&str>,
        workspace_snapshot_id: Option<&str>,
        cli_tool: CliTool,
        resume_id: Option<&str>,
        skip_mcp: bool,
        append_system_prompt: Option<&str>,
        initial_prompt: Option<&str>,
        yolo_mode: Option<bool>,
        request_adapter_options: Option<&HashMap<String, serde_json::Value>>,
        extra_env: Option<&HashMap<String, String>>,
        ssh: Option<&SshConnectionInfo>,
        wsl: Option<&WslLaunchInfo>,
    ) -> Result<String> {
        self.create_session_with_outcome(
            launch_id,
            project_path,
            cols,
            rows,
            workspace_name,
            provider_id,
            None,
            model_id,
            provider_selection,
            launch_profile_id,
            workspace_path,
            workspace_snapshot_id,
            cli_tool,
            resume_id,
            skip_mcp,
            append_system_prompt,
            initial_prompt,
            yolo_mode,
            request_adapter_options,
            extra_env,
            ssh,
            wsl,
            None,
            None,
        )
        .map(|outcome| outcome.session_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_session_with_outcome(
        &self,
        launch_id: Option<&str>,
        project_path: &str,
        cols: u16,
        rows: u16,
        workspace_name: Option<&str>,
        provider_id: Option<&str>,
        provider_account_id: Option<&str>,
        model_id: Option<&str>,
        provider_selection: LaunchProviderSelection,
        launch_profile_id: Option<&str>,
        workspace_path: Option<&str>,
        workspace_snapshot_id: Option<&str>,
        cli_tool: CliTool,
        resume_id: Option<&str>,
        skip_mcp: bool,
        append_system_prompt: Option<&str>,
        initial_prompt: Option<&str>,
        yolo_mode: Option<bool>,
        request_adapter_options: Option<&HashMap<String, serde_json::Value>>,
        extra_env: Option<&HashMap<String, String>>,
        ssh: Option<&SshConnectionInfo>,
        wsl: Option<&WslLaunchInfo>,
        launch_cwd: Option<&str>,
        publisher: Option<&crate::services::terminal_backend::SessionPublisher>,
    ) -> Result<CreateSessionOutcome> {
        // 归一化前端遗留哨兵："new"/空串都视为「新会话」（避免 `--resume new`，
        // 并让 Claude 发号分支正确生效）
        let resume_id = resume_id.filter(|rid| {
            let trimmed = rid.trim();
            !trimmed.is_empty() && trimmed != "new"
        });
        let runtime = if ssh.is_some() {
            LaunchRuntime::Ssh
        } else if wsl.is_some() {
            LaunchRuntime::Wsl
        } else {
            LaunchRuntime::Local
        };
        let _launch_reservation = self.reserve_launch(launch_id)?;
        self.ensure_launch_active(launch_id, "launch.begin")?;
        let local_cwd = launch_cwd.or(workspace_path).unwrap_or(project_path);
        if runtime == LaunchRuntime::Local {
            validate_launch_cwd(local_cwd, None, runtime).map_err(anyhow::Error::new)?;
        } else {
            validate_launch_cwd(project_path, workspace_path, runtime)
                .map_err(anyhow::Error::new)?;
        }
        if let Some(cwd) = launch_cwd {
            anyhow::ensure!(
                !cwd.trim().is_empty() && !cwd.chars().any(char::is_control),
                "Invalid launch cwd"
            );
        }
        let is_ssh = ssh.is_some();
        let resolved_workspace = workspace_name.and_then(|name| {
            self.workspace_service
                .read()
                .as_ref()
                .and_then(|svc| svc.get_workspace(name).ok())
        });
        // Workspace skills live in this machine's data dir: mount root for Claude/Codex,
        // inlined prompt for CLIs that cannot mount. Local and WSL (via /mnt/…); SSH never.
        let workspace_skill_service =
            crate::services::WorkspaceSkillService::new(self.app_paths.clone());
        let workspace_skill_name = resolved_workspace
            .as_ref()
            .map(|w| w.name.as_str())
            .or(workspace_name)
            .filter(|name| !name.trim().is_empty() && ssh.is_none());
        let workspace_skill_mount_root =
            workspace_skill_name.and_then(|name| workspace_skill_service.mount_root(name));
        let runtime_kind = if ssh.is_some() {
            "ssh"
        } else if wsl.is_some() {
            "wsl"
        } else {
            "local"
        };
        let launch_trace_started_at = Instant::now();
        log_launch_stage(
            launch_id,
            None,
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.begin",
            "started",
        );
        let (resolved_profile, profile_diagnostic) = self
            .launch_profile_service
            .read()
            .as_ref()
            .map(|svc| {
                svc.resolve_launch_profile_with_diagnostic(
                    launch_profile_id,
                    resolved_workspace.as_ref(),
                    None,
                    Some(cli_tool.as_id()),
                    Some(runtime_kind),
                )
            })
            .unwrap_or((None, None));
        log_launch_stage(
            launch_id,
            None,
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.profile.resolved",
            "ok",
        );
        let profile_provider_id = resolved_profile
            .as_ref()
            .and_then(|profile| profile.provider_id.as_deref());
        let profile_model_id = resolved_profile
            .as_ref()
            .and_then(|profile| profile.model_id.as_deref());
        // adapter_options 合并：profile 打底，request 覆盖同名键（per-launch 覆盖）
        let mut adapter_options = resolved_profile
            .as_ref()
            .map(|profile| profile.adapter_options.clone())
            .unwrap_or_default();
        if let Some(request_options) = request_adapter_options {
            for (key, value) in request_options {
                adapter_options.insert(key.clone(), value.clone());
            }
        }
        // `[performance]` 一次读齐：Codex 轻量开关经 adapter options 下发（profile /
        // request 显式给了同名键则尊重），并行度环境在后面 spawn 前注入。
        let performance_settings = self.settings_service.get_settings().performance;
        if cli_tool == CliTool::Codex {
            adapter_options
                .entry(cc_cli_adapters::CODEX_LIGHTWEIGHT_OPTION.to_string())
                .or_insert(serde_json::Value::Bool(
                    performance_settings.codex_lightweight_enabled,
                ));
            adapter_options
                .entry(cc_cli_adapters::CODEX_LOW_SPEC_OPTION.to_string())
                .or_insert(serde_json::Value::Bool(
                    performance_settings.codex_low_spec_mode,
                ));
        }
        if cli_tool == CliTool::Pi
            && PiAdapterOptions::from_adapter_options(&adapter_options)
                .map_err(|error| anyhow!("Invalid Pi launch options: {error}"))?
                .transport
                == PiTransport::Rpc
        {
            return Err(anyhow::Error::new(AppError::coded(
                "PI_RPC_PTY_UNSUPPORTED",
                "Pi RPC transport cannot be created as a terminal PTY session; use the Pi RPC service",
            )));
        }
        let workspace_provider_id = resolved_workspace
            .as_ref()
            .and_then(|workspace| workspace.provider_id.as_deref());
        let default_provider_id = self
            .provider_service
            .get_default_provider_id(cli_tool.as_id());
        let providers = self.provider_service.list_providers();
        let mut provider_plan = resolve_provider_plan(
            ProviderResolutionInput {
                cli_tool,
                selection: provider_selection,
                requested_provider_id: provider_id,
                requested_model_id: model_id,
                profile_provider_id,
                profile_model_id,
                workspace_provider_id,
                requested_account_id: provider_account_id,
                profile_account_id: resolved_profile
                    .as_ref()
                    .and_then(|profile| profile.provider_account_id.as_deref()),
                workspace_account_id: resolved_workspace
                    .as_ref()
                    .and_then(|workspace| workspace.provider_account_id.as_deref()),
                default_provider_id: default_provider_id.as_deref(),
                adapter_options: Some(&adapter_options),
            },
            &providers,
            &self.cli_registry,
        )
        .map_err(anyhow::Error::new)?;
        provider_plan.apply_model_adapter_defaults(&mut adapter_options);
        if let Some(model_id) = provider_plan.model_id.as_ref() {
            adapter_options.insert(
                "__ccpanesModelId".to_string(),
                serde_json::Value::String(model_id.clone()),
            );
        } else {
            adapter_options.remove("__ccpanesModelId");
        }
        if let Some(note) = adapt_plan_for_runtime(
            &mut provider_plan,
            runtime,
            cli_tool,
            provider_account_id.is_some_and(|id| !id.trim().is_empty()),
        ) {
            info!(
                cli_tool = cli_tool.as_id(),
                runtime = runtime_kind,
                "{note}"
            );
        }
        validate_provider_runtime(&provider_plan, runtime, cli_tool).map_err(anyhow::Error::new)?;
        // 从 Magpie 路由组 / cc-switch 代理导入的供应商：本机会话先探网关端口，没在跑就明确报错。
        crate::services::relay_gateway_probe::ensure_relay_gateway_reachable(
            &provider_plan,
            runtime,
        )
        .map_err(anyhow::Error::new)?;
        info!(
            cli_tool = cli_tool.as_id(),
            runtime = runtime_kind,
            mode = ?provider_plan.mode,
            source = ?provider_plan.source,
            provider_id = provider_plan
                .provider
                .as_ref()
                .map(|provider| provider.id.as_str())
                .unwrap_or("<native>"),
            account_id = provider_plan.account_id.as_deref().unwrap_or("<none>"),
            "resolved launch provider"
        );
        let mut env_vars = self.settings_service.get_proxy_env_vars();
        // 统一入口：供应商 + 账号 + 目标 CLI → 环境变量。密钥在这里读出，只进本次启动。
        let mut provider_launch_env = self.resolve_provider_launch_env(&provider_plan, cli_tool)?;
        // docs/117：脱敏网关。开关开着且这次该走网关时改写上游地址；网关不可用直接报错拒绝启动。
        // 出站代理按子进程最终环境解析（设置 → runner extra_env → 供应商 / 账号），先合并再取。
        let gateway_proxy_env =
            redact_gateway_launch::gateway_proxy_env(&env_vars, extra_env, &provider_launch_env);
        let mut redact_route = self.route_through_redact_gateway(
            &provider_plan,
            cli_tool,
            runtime == LaunchRuntime::Local,
            &gateway_proxy_env,
            &mut provider_launch_env,
        )?;
        let mut provider_vars = provider_launch_env.env_map();
        let mut provider_custom_vars = provider_launch_env.custom_env_map();
        let provider = provider_plan
            .provider
            .clone()
            .map(|provider| to_cli_provider(provider, &provider_launch_env));
        let provider_conflict_env_remove = if provider_plan.mode == ProviderMode::Managed {
            managed_provider_conflict_env_keys(cli_tool)
                .iter()
                .map(|key| (*key).to_string())
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        // 会话用了登录账号：账号目录就是这次的 CLI 主目录。WSL / SSH 在上面的
        // `validate_provider_runtime` 已被拒绝，走到这里的一定是本机会话。
        let login_account_dir: Option<PathBuf> = provider
            .as_ref()
            .and_then(|provider| provider.config_dir.as_deref())
            .map(PathBuf::from)
            .filter(|dir| !dir.is_file());
        if let Some(dir) = login_account_dir.as_deref() {
            // 默认目录里后来才出现的设置 / 技能 / 指令文件补链接进来（只动 CC-Panes 自己建的目录）。
            crate::services::LoginAccountService::for_provider_service(
                self.provider_service.clone(),
            )
            .refresh_links_for_launch(cli_tool.as_id(), &dir.to_string_lossy());
        }
        log_launch_stage(
            launch_id,
            None,
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.provider.resolved",
            "ok",
        );
        let effective_skip_mcp =
            LaunchProfileService::should_skip_mcp_for_profile(resolved_profile.as_ref(), skip_mcp);
        // 启动档 include_ccpanes_mcp=false 只关 ccpanes 自身（docs/110 批 0），共享与工作空间层
        // 照常注入。WSL 仍走旧语义（关 ccpanes = 全关），批 4 改走 adapter 后再拆。
        let effective_skip_ccpanes_mcp = effective_skip_mcp
            || LaunchProfileService::should_skip_ccpanes_mcp_for_profile(resolved_profile.as_ref());
        let wsl_skip_mcp = effective_skip_ccpanes_mcp;
        let injection_profile = self.cli_registry.injection_profile(cli_tool.as_id());
        // daemon 模式下 create_session 跑在 daemon 进程里，`set_sidecar_resource_dir` 只有 app
        // 侧调用；app 经创建请求的 `sidecarResourceDir` 把资源目录带过来（docs/110 批 1），
        // 旧 app 不带时仍由 `ctl_binary_candidates` 的 exe 同目录候选兜底（有测试钉着）。
        let sidecar_resource_dir = self.effective_sidecar_resource_dir();
        if !is_ssh && !effective_skip_ccpanes_mcp && injection_profile.mcp.ctl_proxy {
            // 写共享文件的 CLI（ccpanes 通道 = StdioProxy / ProjectFile 且声明可走代理：jcode、
            // kimi、antigravity、gemini）必须走 ctl 代理——代理从各会话继承的环境变量拿实例与
            // launchId，共享文件里不落身份也不落 token（docs/104、docs/110 批 2）。force 不受
            // CCPANES_MCP_PROXY 灰度开关约束；ctl 缺失只降级（adapter 退回 HTTP 或不注入），绝不
            // 阻断开终端。其余维持灰度 + 错误上抛的原语义。
            // antigravity 的全局文件（UserFile）同理：所有 agy 会话共享，必须走代理。
            let force_proxy = matches!(
                injection_profile.mcp.ccpanes,
                cc_cli_adapters::McpChannel::StdioProxy
                    | cc_cli_adapters::McpChannel::ProjectFile
                    | cc_cli_adapters::McpChannel::UserFile
            );
            let injected = super::ctl_sidecar::inject_mcp_proxy_options(
                &mut adapter_options,
                sidecar_resource_dir.as_deref(),
                force_proxy,
            );
            match injected {
                Ok(Some(binary)) => info!(
                    cli_tool = cli_tool.as_id(),
                    binary = %binary.display(),
                    "create_session: cc-panes-ctl MCP proxy enabled"
                ),
                Ok(None) => {}
                Err(error) if force_proxy => warn!(
                    cli_tool = cli_tool.as_id(),
                    %error,
                    "create_session: ctl MCP proxy unavailable; ccpanes builtin MCP will not reach this CLI"
                ),
                Err(error) => return Err(error),
            }
        }
        let shared_mcp_service = self.shared_mcp_service.read().clone();
        // daemon 进程不经手配置修改，内存里的副本可能是旧的；远程 MCP 的请求头只存在文件里
        let shared_mcp_config = shared_mcp_service
            .as_ref()
            .map(|svc| svc.load_config())
            .unwrap_or_default();
        let effective_shared_mcp_urls = retain_supported_remote_mcp(
            self.resolve_effective_shared_mcp_urls(
                shared_mcp_service.as_deref(),
                launch_profile_id,
                resolved_workspace.as_ref(),
                cli_tool,
                runtime_kind,
                effective_skip_mcp,
            ),
            &shared_mcp_config,
            &injection_profile,
            runtime_kind,
        );
        log_launch_stage(
            launch_id,
            None,
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.mcp.resolved",
            "ok",
        );
        // Workspace + project-overlay MCP servers (docs/98). Local sessions get everything;
        // WSL only gets HTTP entries (stdio commands in mcp.json are written for this machine,
        // not for the guest); SSH gets none.
        let workspace_mcp_servers = if ssh.is_none() && !effective_skip_mcp {
            let mcp_layers = crate::services::McpConfigService::with_paths(self.app_paths.clone());
            let mut effective = mcp_layers.effective_servers(
                resolved_workspace
                    .as_ref()
                    .map(|w| w.name.as_str())
                    .or(workspace_name),
                project_path,
            );
            if wsl.is_some() {
                let before = effective.len();
                effective.retain(|server| server.config.is_http());
                if effective.len() != before {
                    info!(
                        skipped = before - effective.len(),
                        "create_session: stdio workspace/project MCP servers are not injected into WSL"
                    );
                }
            }
            crate::services::effective_servers_to_json(&effective)
        } else {
            Default::default()
        };
        let workspace_mcp_server_names = workspace_mcp_servers.keys().cloned().collect::<Vec<_>>();
        // 只认 stdio 的 CLI（jcode）需要共享服务器的源命令而非 HTTP 桥 URL（docs/104）
        let shared_mcp_stdio =
            shared_mcp_stdio_specs(&effective_shared_mcp_urls, &shared_mcp_config);
        let shared_mcp_remote =
            shared_mcp_remote_specs(&effective_shared_mcp_urls, &shared_mcp_config);
        let allowed_mcp_server_ids = allowed_mcp_server_ids_for_profile(
            resolved_profile.as_ref(),
            &shared_mcp_config,
            &workspace_mcp_server_names,
        );
        let disable_unlisted_mcp_servers = launch_profile_isolates_mcp(resolved_profile.as_ref());
        let selected_mcp_config_toml =
            selected_shared_mcp_config_toml_for_codex(&allowed_mcp_server_ids, &shared_mcp_config);
        let sync_project_hooks =
            LaunchProfileService::should_sync_project_hooks_for_profile(resolved_profile.as_ref());
        // per-launch YOLO 覆盖：Some = 请求显式指定，None = 跟随 profile 解析值
        let effective_yolo_mode = yolo_mode.unwrap_or_else(|| {
            resolved_profile
                .as_ref()
                .map(|profile| profile.yolo_mode)
                .unwrap_or(false)
        });
        // 分层原生配置：中转站片段 ← 运行配置片段 ← CC-Panes 显式字段（services::native_config）。
        // 结果放进 adapter options，本机 / WSL / SSH 各自取用；Claude 的 [1m] 后缀也在这里补齐。
        crate::services::native_config::apply_to_adapter_options(
            &mut adapter_options,
            cli_tool.as_id(),
            provider_plan.provider.as_ref(),
            resolved_profile.as_ref(),
            provider_plan.model_id.as_deref(),
            effective_yolo_mode,
        );
        // 方案 A：显式选中的启动配置因 CLI/运行环境不匹配被静默丢弃时，不再无声回落——
        // 记录 warn 并向前端广播提示，避免 YOLO 等 profile 级设置无声失效。
        if let Some(diagnostic) = profile_diagnostic.as_ref() {
            warn!(
                requested_profile = %diagnostic.requested_profile_name,
                cli = cli_tool.as_id(),
                runtime = runtime_kind,
                cli_mismatch = diagnostic.cli_mismatch,
                runtime_mismatch = diagnostic.runtime_mismatch,
                used_profile = diagnostic.used_profile_name.as_deref().unwrap_or("<none>"),
                "所选启动配置不适用于当前 CLI/运行环境，已回落到默认配置（YOLO 等 profile 级设置可能未生效）"
            );
            if let Some(emitter) = self.emitter.read().as_ref() {
                let _ = emitter.emit(
                    EV::TERMINAL_LAUNCH_WARNING,
                    serde_json::json!({
                        "kind": "profileMismatch",
                        "launchId": launch_id,
                        "projectPath": project_path,
                        "cliTool": cli_tool.as_id(),
                        "runtimeKind": runtime_kind,
                        "requestedProfileId": diagnostic.requested_profile_id,
                        "requestedProfileName": diagnostic.requested_profile_name,
                        "cliMismatch": diagnostic.cli_mismatch,
                        "runtimeMismatch": diagnostic.runtime_mismatch,
                        "usedProfileId": diagnostic.used_profile_id,
                        "usedProfileName": diagnostic.used_profile_name,
                        "yoloEffective": effective_yolo_mode,
                    }),
                );
            }
        }
        let library_skill_mount =
            self.library_skill_mount(cli_tool, runtime_kind, resolved_profile.as_ref());
        let mounted_library_ids = library_skill_mount
            .as_ref()
            .map(|mount| mount.mounted_ids.clone())
            .unwrap_or_default();
        let profile_skill_prompt = self.launch_profile_service.read().as_ref().and_then(|svc| {
            svc.session_skill_prompt_for_profile_with_mounted(
                resolved_profile.as_ref(),
                &mounted_library_ids,
            )
        });
        let portable_bundled_skill_prompt = self.portable_bundled_skill_prompt(
            cli_tool,
            runtime_kind,
            resolved_profile.as_ref(),
            !effective_skip_ccpanes_mcp,
        );
        let workspace_skill_prompt = match workspace_skill_name {
            Some(name)
                if uses_portable_skill_session_prompt_fallback(
                    &self.cli_registry,
                    cli_tool,
                    runtime_kind,
                ) =>
            {
                let skills = workspace_skill_service.read_all(name).unwrap_or_default();
                workspace_skill_session_prompt(resolved_profile.as_ref(), &skills)
            }
            _ => None,
        };
        let launch_append_system_prompt = merge_session_prompts([
            append_system_prompt.map(str::to_string),
            portable_bundled_skill_prompt,
            workspace_skill_prompt,
            profile_skill_prompt.clone(),
        ]);
        if let Some(extra_env) = extra_env {
            for (key, value) in extra_env {
                if Self::is_valid_env_key(key) {
                    env_vars.insert(key.clone(), value.clone());
                } else {
                    warn!("Skipping runner env var with invalid key: {}", key);
                }
            }
        }
        if matches!(cli_tool, CliTool::Pi | CliTool::Omp)
            && provider_plan.mode == ProviderMode::Managed
        {
            Self::clear_managed_pi_environment(&mut env_vars, cli_tool);
        }
        // Managed Provider is authoritative for this launch. The Pi family
        // rebuilds its provider environment in the adapter because its
        // documented variables differ from the generic Provider map (for
        // example OPENAI_API_KEY vs CODEX_API_KEY); injecting both would leave
        // unrelated credentials in the child process.
        if !matches!(cli_tool, CliTool::Pi | CliTool::Omp) {
            env_vars.extend(provider_vars.clone());
        }
        if redact_route.is_routed() {
            redact_gateway_launch::ensure_loopback_no_proxy(
                &mut env_vars,
                &mut provider_vars,
                &mut provider_custom_vars,
            );
        }
        let emitter = self.emitter.read().clone().ok_or_else(|| {
            anyhow!("TerminalService not initialized: emitter not set (call set_emitter first)")
        })?;
        let notifier = self.notifier.read().clone().ok_or_else(|| {
            anyhow!("TerminalService not initialized: notifier not set (call set_notifier first)")
        })?;
        let settings_service = self.settings_service.clone();
        let session_id = Uuid::new_v4().to_string();
        if let Some(token) = redact_route.token() {
            crate::services::redact_gateway::RedactGateway::global()
                .bind_session(token, &session_id);
        }
        let managed_pi_state_cleanup = (matches!(cli_tool, CliTool::Pi | CliTool::Omp)
            && provider_plan.mode == ProviderMode::Managed
            && ssh.is_none()
            && wsl.is_none())
        .then(|| {
            PiManagedStateCleanup::for_managed_dir(
                self.app_paths.data_dir().to_path_buf(),
                session_id.clone(),
                Self::pi_family_managed_state_dir_name(cli_tool)
                    .expect("pi-family gate checked above"),
            )
        });
        let mut pending_pi_managed_state_cleanup =
            PendingPiManagedStateCleanup::new(managed_pi_state_cleanup.clone());
        let mut managed_wsl_pi_state_cleanup: Option<WslManagedPiStateCleanup> = None;
        // 新会话由 CC-Panes 发号（如 claude/grok 的 --session-id），启动前即确定 resume id。
        // 是否支持发号由 adapter 能力声明决定；resume 场景复用原 id，无需发号；
        // 不支持发号的 CLI（如 codex）走各自的捕获通道。
        let issued_session_id =
            Self::should_issue_session_id(&self.cli_registry, cli_tool, resume_id)
                .then(|| Uuid::new_v4().to_string());

        // 注入终端环境变量（macOS Release .app 从 Finder 启动时不继承终端环境）
        crate::utils::ensure_cli_color_env(&mut env_vars);
        // GUI 应用不继承 shell locale（macOS 从 Finder/Dock 启动即如此），不补的话
        // 整条会话跑在 LC_CTYPE=C 下，多字节文本的字符数与显示宽度都会算错。
        // 已经是 UTF-8 则不动——判据与 WSL Codex 那条路径一致。
        crate::utils::ensure_utf8_locale(&mut env_vars);
        // 并行度环境（docs/107 P2）：CARGO_BUILD_JOBS / MAKEFLAGS / … / RIPGREP_CONFIG_PATH。
        // 用户进程环境或启动档里已有的键不覆盖；SSH 不带路径键（远端没有 rgrc）。
        // 实际写入的键记下来，WSL 分支据此追加 WSLENV 条目。
        let perf_env_runtime = if ssh.is_some() {
            crate::utils::PerfEnvRuntime::Ssh
        } else if wsl.is_some() {
            crate::utils::PerfEnvRuntime::Wsl
        } else {
            crate::utils::PerfEnvRuntime::Local
        };
        let perf_env_plan = crate::utils::build_perf_env(
            &performance_settings,
            crate::models::performance_settings::logical_cores(),
            self.app_paths.data_dir(),
            perf_env_runtime,
        );
        let perf_env_applied_keys = crate::utils::apply_perf_env(&mut env_vars, &perf_env_plan);
        env_vars.insert("CC_PANES_PTY_SESSION_ID".to_string(), session_id.clone());
        if let Some(workspace_snapshot_id) = workspace_snapshot_id {
            env_vars.insert(
                "CC_PANES_WORKSPACE_SNAPSHOT_ID".to_string(),
                workspace_snapshot_id.to_string(),
            );
        }
        if let Some(launch_id) = launch_id {
            env_vars.insert("CC_PANES_LAUNCH_ID".to_string(), launch_id.to_string());
        }
        env_vars.insert(
            "CC_PANES_CLI_TOOL".to_string(),
            cli_tool.as_id().to_string(),
        );
        env_vars.insert(
            "CC_PANES_RUNTIME_KIND".to_string(),
            runtime_kind.to_string(),
        );
        if let Some(prompt) = profile_skill_prompt.as_ref() {
            env_vars.insert("CC_PANES_LAUNCH_PROFILE_SKILLS".to_string(), prompt.clone());
        }
        if let Some(wsl) = wsl {
            if let Some(distro) = wsl
                .distro
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            {
                env_vars.insert("CC_PANES_WSL_DISTRO".to_string(), distro.to_string());
            }
        }

        // 让会话内的人与 AI 直接够得到 cc-panes-ctl（orchestrator 死时仍可经 daemon
        // 接管会话）。只写这一个绝对路径变量，**不碰 PATH**——原因见
        // ctl_sidecar::session_ctl_env_value 的文档注释。
        if let Some(ctl_path) =
            super::ctl_sidecar::session_ctl_env_value(sidecar_resource_dir.as_deref(), is_ssh)
        {
            env_vars.insert(
                super::ctl_sidecar::SESSION_CTL_ENV_KEY.to_string(),
                ctl_path,
            );
        }

        if wsl.is_some() {
            match super::ctl_sidecar::materialize_wsl_runner(self.app_paths.data_dir()) {
                Ok(path) => {
                    env_vars.insert("CC_PANES_RUN".into(), path.to_string_lossy().into_owned());
                }
                Err(error) => warn!(%error, "failed to materialize native WSL heavy runner"),
            }
        }

        // 数据目录下发（SSH 不下发；WSL 进 WSLENV 带 /p）。
        apply_session_data_dir_env(&mut env_vars, self.app_paths.data_dir(), perf_env_runtime);

        // 解析 Shell 配置
        let shell_id = self.settings_service.get_settings().terminal.shell.clone();

        env_vars.insert(
            "CC_PANES_PROJECT_PATH".to_string(),
            project_path.to_string(),
        );
        let canonical_workspace_name = resolved_workspace
            .as_ref()
            .map(|w| w.name.as_str())
            .or(workspace_name);
        if let Some(name) = canonical_workspace_name {
            if !name.trim().is_empty() {
                env_vars.insert("CC_PANES_WORKSPACE_NAME".to_string(), name.to_string());
                // plan 归档落工作空间层（docs/98 第三批）。SSH 远端看不到本机数据目录，不下发；
                // WSL 经 WSLENV `/p` 翻成 /mnt/... 路径。
                if !is_ssh {
                    env_vars.insert(
                        "CC_PANES_PLANS_DIR".to_string(),
                        self.app_paths
                            .workspace_plans_dir(name)
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
            }
        }
        // workspace 根路径（用于 plan-as-memory 钩子的分级归档）。默认工作空间的 path 就是
        // 数据目录——不暴露给 hook，否则 plan 归档会写进 ~/.cc-panes/.ccpanes/（docs/98）。
        if let Some(ws_path) = resolved_workspace
            .as_ref()
            .and_then(|w| w.path.as_deref())
            .filter(|p| !p.trim().is_empty())
            .filter(|p| !Path::new(p).starts_with(self.app_paths.data_dir()))
        {
            env_vars.insert("CC_PANES_WORKSPACE_PATH".to_string(), ws_path.to_string());
        }

        let orchestrator_info_for_launch = if is_ssh {
            None
        } else {
            self.healthy_orchestrator_info()
        };

        // 注入 Orchestrator API 信息到所有 PTY 会话（仅本地模式）
        if let Some(info) = orchestrator_info_for_launch.as_ref() {
            env_vars.insert("CC_PANES_API_PORT".to_string(), info.port.to_string());
            env_vars.insert("CC_PANES_API_TOKEN".to_string(), info.token.clone());
            env_vars.insert(
                "CC_PANES_API_BASE_URL".to_string(),
                format!("http://127.0.0.1:{}", info.port),
            );
        }

        // WSL 透传：把 CC_PANES_* env 通过 WSLENV 暴露给 WSL 子进程
        // （Windows env 默认不进 WSL，必须列出 key；纯字符串用裸 key 即可，无需 /p。
        // 例外是 CC_PANES_CTL —— 它是**路径**，必须带 /p 才会被翻成 /mnt/... 形式）
        if wsl.is_some() {
            let mut wsl_keys: Vec<&str> = vec![
                "CC_PANES_CLI_TOOL",
                "CC_PANES_PROJECT_PATH",
                "CC_PANES_PTY_SESSION_ID",
                "CC_PANES_RUNTIME_KIND",
                "CC_PANES_WORKSPACE_NAME",
            ];
            if env_vars.contains_key("CC_PANES_WORKSPACE_PATH") {
                wsl_keys.push("CC_PANES_WORKSPACE_PATH");
            }
            if env_vars.contains_key("CC_PANES_PLANS_DIR") {
                wsl_keys.push("CC_PANES_PLANS_DIR/p");
            }
            if env_vars.contains_key("CC_PANES_API_TOKEN") {
                wsl_keys.extend([
                    "CC_PANES_API_BASE_URL",
                    "CC_PANES_API_PORT",
                    "CC_PANES_API_TOKEN",
                ]);
            }
            if env_vars.contains_key("CC_PANES_LAUNCH_ID") {
                wsl_keys.push("CC_PANES_LAUNCH_ID");
            }
            if env_vars.contains_key("CC_PANES_TASK_BINDING_ID") {
                wsl_keys.push("CC_PANES_TASK_BINDING_ID");
            }
            if env_vars.contains_key("CC_PANES_DISPATCH_TASK_ID") {
                wsl_keys.push("CC_PANES_DISPATCH_TASK_ID");
            }
            if env_vars.contains_key("CC_PANES_WORKSPACE_SNAPSHOT_ID") {
                wsl_keys.push("CC_PANES_WORKSPACE_SNAPSHOT_ID");
            }
            if env_vars.contains_key(super::ctl_sidecar::SESSION_CTL_ENV_KEY) {
                // /p = 路径翻译。WSL 内敲 `"$CC_PANES_CTL" status` 即可（走 interop
                // 跑 Windows 那份 exe，它的 127.0.0.1 正好是服务在听的那个）。
                wsl_keys.push("CC_PANES_CTL/p");
            }
            if env_vars.contains_key("CC_PANES_RUN") {
                wsl_keys.push("CC_PANES_RUN/p");
            }
            let mut wsl_entries = wsl_keys
                .iter()
                .map(|key| key.to_string())
                .collect::<Vec<_>>();
            // 并行度键：纯数值裸 key；RIPGREP_CONFIG_PATH 是宿主路径，/p 让 WSL 翻成 /mnt/...
            wsl_entries.extend(crate::utils::perf_env::wslenv_entries(
                &perf_env_applied_keys,
            ));
            let injected = wsl_entries.join(":");
            let merged = match env_vars.get("WSLENV") {
                Some(existing) if !existing.is_empty() => {
                    format!("{}:{}", existing, injected)
                }
                _ => injected,
            };
            env_vars.insert("WSLENV".to_string(), merged);
        }

        // 三分支汇合后 cwd 一律是「项目/工作空间的 Windows 路径」，光看 cwd 分不出启动形态，
        // 后面 Windows Codex 的 PowerShell bootstrap 要靠这个标志把 WSL/SSH 排除掉。
        #[cfg(windows)]
        let is_local_launch = ssh.is_none() && wsl.is_none();

        // SSH 模式 vs 本地模式分支
        let mut wsl_rollout_cwd = None;
        // W6：WSL 配额（systemd scope / nice）的结果，spawn 后覆盖 wsl.exe 那个 Job 的结果。
        let mut wsl_scope_outcome: Option<PolicyOutcome> = None;
        // W6：Applied 时实际下发的配额摘要（`CPUWeight=20, MemoryHigh=25%`），进 reason。
        let mut wsl_scope_summary: Option<String> = None;
        // 实际启动所用的发行版：请求里 `wsl.distro` 为空时回退默认发行版，解析结果只在
        // resolve_wsl_launch 里。此前所有事件/记录都直接取请求值，默认发行版启动的
        // launch_history.wsl_distro 与 status 事件的 wslDistro 恒为 null。
        let mut resolved_wsl_distro: Option<String> = None;
        let (cwd, command, args, env_remove, ssh_remote_command) = if let Some(ssh_info) = ssh {
            // 新连接走应用内 SSH2 channel；旧配置缺少认证元数据时保留系统 ssh 回退。
            // 跳过 MCP 注入、Orchestrator 信息注入；续接、初始 prompt 等也没有接到 SSH（下面逐个上报）
            let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
            let mut remote_launch = ssh_info.clone();
            if let Some(cwd) = launch_cwd {
                anyhow::ensure!(
                    cwd.starts_with('/') || cwd == "~" || cwd.starts_with("~/"),
                    "SSH launch cwd must be absolute"
                );
                remote_launch.remote_path = cwd.to_string();
            }
            let embedded = self
                .ssh_connection_service
                .can_use_embedded_terminal(ssh_info);
            // 系统 ssh 回退只能把凭证拼进命令行（本机 ssh 进程参数 + 远端 shell argv 都可见），
            // 托管供应商在这条路上一律拒绝；应用内 SSH2 通道走带外文件，安全放行。
            if !embedded && provider_plan.mode == ProviderMode::Managed {
                return Err(anyhow::Error::new(AppError::coded(
                    "PROVIDER_SSH_MANAGED_UNSAFE",
                    "Managed providers over SSH need the built-in SSH connection; this machine falls back to the system ssh, which would expose credentials in process arguments. Re-save the SSH machine with its authentication method to enable the built-in connection.",
                )));
            }
            let adapter = match cli_tool {
                CliTool::None => None,
                _ => Some(
                    self.cli_registry
                        .get(cli_tool.as_id())
                        .ok_or_else(|| anyhow!("Unknown CLI tool: {}", cli_tool.as_id()))?
                        .as_ref(),
                ),
            };
            if adapter.is_some() {
                let requested = LaunchArgsInput {
                    resume_id,
                    append_system_prompt: launch_append_system_prompt.as_deref(),
                    initial_prompt,
                    ..LaunchArgsInput::new(
                        launch_args::LaunchRuntime::Ssh,
                        &remote_launch.remote_path,
                        &adapter_options,
                    )
                };
                let dropped = requested.dropped(SSH_UNFORWARDED_OPTIONS);
                if !dropped.is_empty() {
                    warn!(
                        session_id = %session_id,
                        cli_tool = cli_tool.as_id(),
                        ?dropped,
                        "create_session: these launch options are not forwarded over SSH"
                    );
                }
            }
            let (remote_command, ssh_secret_env) = Self::build_ssh_remote_command(
                &session_id,
                &remote_launch,
                adapter,
                &provider_vars,
                provider.as_ref(),
                effective_yolo_mode,
                &env_vars,
                embedded,
                &adapter_options,
            )?;
            let (cmd, cmd_args) = if embedded {
                (
                    format!("ssh2://{}:{}", ssh_info.host, ssh_info.port),
                    Vec::new(),
                )
            } else {
                self.build_ssh_command(ssh_info, &remote_command)?
            };
            info!(
                session_id = %session_id,
                host = %ssh_info.host,
                remote_path = %ssh_info.remote_path,
                cli_tool = ?cli_tool,
                embedded,
                "create_session: SSH mode"
            );
            (
                home,
                cmd,
                cmd_args,
                vec![],
                embedded.then_some((remote_command, ssh_secret_env)),
            )
        } else if let Some(wsl_info) = wsl {
            let cwd = match workspace_path {
                Some(ws_path) => PathBuf::from(ws_path),
                None => PathBuf::from(project_path),
            };
            let cli_tool_id = cli_tool.as_id();
            let mut env_remove = WSL_PROXY_ENV_KEYS
                .iter()
                .map(|key| key.to_string())
                .collect::<Vec<_>>();
            if provider_plan.mode == ProviderMode::Managed {
                env_remove.extend(provider_conflict_env_remove.iter().cloned());
                env_remove.sort();
                env_remove.dedup();
            }
            strip_wsl_proxy_env_vars(&mut env_vars);
            let mut resolved_wsl = self.resolve_wsl_launch(wsl_info, &session_id)?;
            wsl_scope_outcome = resolved_wsl.scope_outcome.clone();
            wsl_scope_summary = resolved_wsl.scope_summary.clone();
            resolved_wsl_distro = Some(resolved_wsl.distro.clone());
            // hook 的 session-started 上报从这个变量取 wslDistro；上面按请求值写入的
            // 那份在默认发行版时根本没写，这里用解析结果覆盖/补上。
            env_vars.insert(
                "CC_PANES_WSL_DISTRO".to_string(),
                resolved_wsl.distro.clone(),
            );
            if let Some(cwd) = launch_cwd {
                self.apply_wsl_launch_cwd(&mut resolved_wsl, cwd)?;
                wsl_rollout_cwd = resolved_wsl.launch_cwd.clone();
            }
            let wsl_mcp_proxy_enabled = !wsl_skip_mcp
                && cc_cli_adapters::mcp_proxy_invocation_from_options(
                    &adapter_options,
                    self.app_paths.data_dir(),
                    launch_id,
                )
                .is_some();
            if wsl_mcp_proxy_enabled {
                wsl_mcp_proxy::configure_interop_command(
                    &mut adapter_options,
                    &resolved_wsl.wsl_path,
                    &resolved_wsl.distro,
                )?;
            }

            // agy 的项目 hooks 只在本机生效（每会话 staging 经 `--add-dir` 交给 agy，WSL 启动不经
            // adapter）：不往 WSL 目录写缓存，免得留下卸载清理找不到的文件。
            if cli_tool_id != "none" && cli_tool != CliTool::Antigravity {
                let hooks_project_path = workspace_path.unwrap_or(project_path);
                let launch_hooks_path = resolved_wsl.launch_cwd_host_path();
                if sync_project_hooks {
                    let hook_sync_result = self.sync_wsl_project_hooks_with_timeout(
                        cli_tool,
                        hooks_project_path,
                        launch_hooks_path.as_deref(),
                        project_path,
                    );

                    if let Err(error) = hook_sync_result {
                        warn!(
                            session_id = %session_id,
                            cli_tool = cli_tool_id,
                            project_path = hooks_project_path,
                            error = %error,
                            "create_session: failed to sync project hooks before WSL launch; continuing"
                        );
                    }
                } else {
                    info!(
                        session_id = %session_id,
                        cli_tool = cli_tool_id,
                        project_path = hooks_project_path,
                        "create_session: launch profile disabled WSL project skill hook sync"
                    );
                }
            }

            if matches!(
                cli_tool,
                CliTool::Codex | CliTool::Claude | CliTool::Opencode
            ) && !wsl_skip_mcp
            {
                if let Some(port_value) = env_vars.get("CC_PANES_API_PORT") {
                    match port_value.parse::<u16>() {
                        Ok(port) => match self.resolve_reachable_wsl_windows_host(
                            &resolved_wsl.wsl_path,
                            &resolved_wsl.distro,
                            port,
                        ) {
                            Ok(host) => {
                                resolved_wsl.windows_host = Some(host.clone());
                                if let Some(port_value) = env_vars.get("CC_PANES_API_PORT") {
                                    env_vars.insert(
                                        "CC_PANES_API_BASE_URL".to_string(),
                                        format!("http://{}:{}", host, port_value),
                                    );
                                }
                            }
                            Err(error) => {
                                warn!(
                                    distro = %resolved_wsl.distro,
                                    port = %port,
                                    error = %error,
                                    "create_session: failed to resolve reachable Windows host for WSL MCP injection; continuing without MCP"
                                );
                            }
                        },
                        Err(error) => {
                            warn!(
                                port_value = %port_value,
                                error = %error,
                                "create_session: invalid orchestrator port for WSL MCP injection; continuing without MCP"
                            );
                        }
                    }
                }
            }

            // 工作空间层里能进 WSL 的部分：HTTP 型 MCP（按启动档 allowed 过滤）+ skill 目录（/mnt 路径）。
            let wsl_workspace_injection = wsl_codex::WslWorkspaceInjection::build(
                &workspace_mcp_servers,
                &allowed_mcp_server_ids,
                disable_unlisted_mcp_servers,
                &skill_mount_paths_for_profile(
                    resolved_profile.as_ref(),
                    &self.app_paths.builtin_skills_dir(),
                    workspace_skill_mount_root.as_deref(),
                ),
                workspace_skill_mount_root.as_deref(),
                workspace_skill_name,
            );

            let (cmd, cmd_args) = match cli_tool {
                CliTool::None => self.build_wsl_shell_command(&resolved_wsl)?,
                CliTool::Codex => {
                    cc_cli_adapters::CodexAdapter::ensure_yolo_wsl_project_trust(
                        &resolved_wsl.wsl_path,
                        &resolved_wsl.distro,
                        resolved_wsl.project_cwd(),
                        effective_yolo_mode,
                    );
                    // 收口 #7：清掉 WSL 内 ~/.codex/config.toml 残留的旧 CC-Panes ccpanes 段
                    // （本地迁移只动 Windows 侧，够不到 WSL Linux 侧这份）。best-effort。
                    if !wsl_skip_mcp {
                        cc_cli_adapters::CodexAdapter::migrate_stale_wsl_ccpanes_mcp_config(
                            &resolved_wsl.wsl_path,
                            &resolved_wsl.distro,
                        );
                    }
                    if !wsl_mcp_proxy_enabled {
                        self.ensure_wsl_codex_mcp_registered(
                            &session_id,
                            &resolved_wsl,
                            &env_vars,
                            wsl_skip_mcp,
                        )?;
                    }
                    self.build_wsl_command(
                        &resolved_wsl,
                        &session_id,
                        &env_vars,
                        &provider_vars,
                        provider.as_ref(),
                        resume_id,
                        launch_append_system_prompt.as_deref(),
                        initial_prompt,
                        wsl_skip_mcp,
                        &effective_shared_mcp_urls,
                        &allowed_mcp_server_ids,
                        disable_unlisted_mcp_servers,
                        &selected_mcp_config_toml,
                        effective_yolo_mode,
                        &adapter_options,
                        &wsl_workspace_injection,
                    )?
                }
                // 其余 CLI 走同一个 builder：可执行名与参数都由适配器给出（docs/124 launch 组），
                // 这里的三态（shell / codex 专线 / 其余）只区分 WSL 侧的前置脚本。
                CliTool::Claude
                | CliTool::Gemini
                | CliTool::Opencode
                | CliTool::Cursor
                | CliTool::Grok
                | CliTool::Pi
                | CliTool::Omp
                | CliTool::Jcode
                | CliTool::Antigravity
                | CliTool::Kiro
                | CliTool::Fx
                | CliTool::Muse
                | CliTool::Freehand
                | CliTool::Kimi => self.build_wsl_supported_cli_command(
                    &resolved_wsl,
                    cli_tool,
                    &session_id,
                    &mut env_vars,
                    &provider_vars,
                    provider.as_ref(),
                    resume_id,
                    issued_session_id.as_deref(),
                    launch_append_system_prompt.as_deref(),
                    initial_prompt,
                    wsl_skip_mcp,
                    effective_yolo_mode,
                    &adapter_options,
                    &effective_shared_mcp_urls,
                    &wsl_workspace_injection,
                )?,
            };

            if matches!(cli_tool, CliTool::Pi | CliTool::Omp)
                && provider_plan.mode == ProviderMode::Managed
            {
                managed_wsl_pi_state_cleanup = Some(WslManagedPiStateCleanup::new(
                    &resolved_wsl,
                    &session_id,
                    Self::pi_family_managed_state_dir_name(cli_tool)
                        .expect("pi-family gate checked above"),
                ));
            }

            info!(
                session_id = %session_id,
                distro = %resolved_wsl.distro,
                remote_path = %resolved_wsl.remote_path,
                cli_tool = ?cli_tool,
                "create_session: WSL mode"
            );

            (cwd, cmd, cmd_args, env_remove, None)
        } else {
            // Only the process cwd changes; project/workspace identity and add-dir stay intact.
            let cwd = PathBuf::from(local_cwd);

            let cli_tool_id = cli_tool.as_id();

            // 命令：根据 cli_tool 分发（通过 Registry 适配器层）
            let (cmd, cmd_args, cmd_env_remove) = if cli_tool_id == "none" {
                let (c, shell_args) = resolve_shell(shell_id.as_deref());
                // 纯 shell 标签页注入 OSC 133/7 集成脚本（失败时透传）
                let (c, shell_args) = shell_integration::apply(
                    self.app_paths.data_dir(),
                    c,
                    shell_args,
                    &mut env_vars,
                );
                (c, shell_args, vec![])
            } else {
                let adapter = self
                    .cli_registry
                    .get(cli_tool_id)
                    .ok_or_else(|| anyhow!("Unknown CLI tool: {}", cli_tool_id))?;

                let hooks_project_path = workspace_path.unwrap_or(project_path);
                log_launch_stage(
                    launch_id,
                    Some(&session_id),
                    cli_tool,
                    runtime_kind,
                    launch_trace_started_at,
                    "launch.project_hooks.begin",
                    "started",
                );
                let mut project_hooks_outcome = hooks_sync::HOOKS_OUTCOME_OK;
                if sync_project_hooks {
                    let result = self.sync_local_project_hooks_with_timeout(
                        hooks_project_path,
                        local_cwd,
                        cli_tool_id,
                    );
                    project_hooks_outcome = hooks_sync::hooks_outcome(&result);
                    if let Err(error) = result {
                        warn!(
                            session_id = %session_id,
                            cli_tool = cli_tool_id,
                            project_path = hooks_project_path,
                            error = %error,
                            "create_session: failed to sync project hooks before launch; continuing"
                        );
                    }
                } else {
                    info!(
                        session_id = %session_id,
                        cli_tool = cli_tool_id,
                        project_path = hooks_project_path,
                        "create_session: launch profile disabled project skill hook sync"
                    );
                }
                log_launch_stage(
                    launch_id,
                    Some(&session_id),
                    cli_tool,
                    runtime_kind,
                    launch_trace_started_at,
                    "launch.project_hooks.end",
                    project_hooks_outcome,
                );

                // 自动注入 Spec prompt（仅 CLI 工具模式，且无显式 prompt/运行配置 Skill 时）
                let spec_prompt = if launch_append_system_prompt.is_none() {
                    self.generate_spec_prompt(project_path)
                } else {
                    None
                };
                let effective_prompt =
                    merge_session_prompts([launch_append_system_prompt.clone(), spec_prompt]);
                let mut local_adapter_options = adapter_options.clone();
                // 显式 launch cwd：从 cwd 读项目配置的 CLI 要把 MCP 文件写在这里
                // （CliAdapterContext::launch_dir；没有时退回工作空间 / 项目路径，与 local_cwd 同口径）。
                if let Some(cwd) = launch_cwd.map(str::trim).filter(|cwd| !cwd.is_empty()) {
                    local_adapter_options.insert(
                        cc_cli_adapters::LAUNCH_CWD_OPTION.to_string(),
                        serde_json::Value::String(cwd.to_string()),
                    );
                }
                // 每会话物化 hooks 的 CLI（agy）要知道启动前同步的结果：失败 / 跳过时启动目录里的
                // 缓存可能是旧的，不能再用。命令按本次安装的 cli-hook 路径现生成。
                if cli_tool == CliTool::Antigravity {
                    let sync_state = if !sync_project_hooks {
                        "skipped"
                    } else if project_hooks_outcome == hooks_sync::HOOKS_OUTCOME_OK {
                        "synced"
                    } else {
                        "failed"
                    };
                    local_adapter_options.insert(
                        cc_cli_adapters::PROJECT_HOOKS_SYNC_OPTION.to_string(),
                        serde_json::Value::String(sync_state.to_string()),
                    );
                    match crate::services::ProjectCliHooksService::get_hook_binary_path() {
                        Ok(path) => {
                            local_adapter_options.insert(
                                cc_cli_adapters::HOOK_BINARY_OPTION.to_string(),
                                serde_json::Value::String(path.to_string_lossy().into_owned()),
                            );
                        }
                        Err(error) => warn!(
                            session_id = %session_id,
                            %error,
                            "create_session: cc-panes-cli-hook binary not found; agy project hooks skipped"
                        ),
                    }
                }
                // 项目级 MCP 文件只准写进已登记的根：工作空间根 + 其中的项目 + 本次的项目路径
                // （默认工作空间的 path 是数据目录，不算）。
                local_adapter_options.insert(
                    cc_cli_adapters::REGISTERED_ROOTS_OPTION.to_string(),
                    serde_json::json!(registered_mcp_roots(
                        project_path,
                        resolved_workspace.as_ref(),
                        self.app_paths.data_dir(),
                    )),
                );
                if cli_tool == CliTool::Claude && provider_plan.mode == ProviderMode::Managed {
                    local_adapter_options.insert(
                        cc_cli_adapters::MANAGED_PROVIDER_ENV_OPTION.to_string(),
                        serde_json::to_value(&provider_vars)?,
                    );
                    if !provider_custom_vars.is_empty() {
                        local_adapter_options.insert(
                            cc_cli_adapters::MANAGED_PROVIDER_CUSTOM_ENV_OPTION.to_string(),
                            serde_json::to_value(&provider_custom_vars)?,
                        );
                    }
                }

                // docs/113：启动档选了 hub 投递且这次组合支持时，把共享 MCP 收成一条 ccpanes-hub
                let hub_injection = launch_uses_mcp_hub(
                    resolved_profile.as_ref(),
                    &injection_profile,
                    runtime_kind,
                )
                .then(|| {
                    let info = orchestrator_info_for_launch.as_ref()?;
                    crate::services::mcp_hub::apply_hub_injection(
                        &effective_shared_mcp_urls,
                        &shared_mcp_config,
                        info.port,
                        &info.token,
                    )
                })
                .flatten();
                let (shared_mcp_urls, hub_covered_mcp_servers) = match hub_injection {
                    Some(hub) => {
                        info!(
                            session_id = %session_id,
                            covered = ?hub.covered,
                            "create_session: shared MCP served through ccpanes-hub"
                        );
                        (hub.urls, hub.covered)
                    }
                    None => (effective_shared_mcp_urls, Vec::new()),
                };
                let mut shared_mcp_stdio = shared_mcp_stdio;
                let mut shared_mcp_remote = shared_mcp_remote;
                shared_mcp_stdio.retain(|name, _| shared_mcp_urls.contains_key(name));
                shared_mcp_remote.retain(|name, _| shared_mcp_urls.contains_key(name));

                let ctx = CliAdapterContext {
                    session_id: session_id.clone(),
                    project_path: project_path.to_string(),
                    workspace_path: workspace_path.map(|s| s.to_string()),
                    provider: provider.clone(),
                    executable_override: self
                        .settings_service
                        .get_settings()
                        .cli_launchers
                        .command_for(cli_tool_id)
                        .map(str::to_string),
                    adapter_options: local_adapter_options,
                    resume_id: resume_id.map(|s| s.to_string()),
                    issued_session_id: issued_session_id.clone(),
                    skip_mcp: effective_skip_mcp,
                    skip_ccpanes_mcp: effective_skip_ccpanes_mcp,
                    yolo_mode: effective_yolo_mode,
                    append_system_prompt: effective_prompt,
                    initial_prompt: initial_prompt.map(|s| s.to_string()),
                    orchestrator_port: orchestrator_info_for_launch.as_ref().map(|i| i.port),
                    orchestrator_token: orchestrator_info_for_launch
                        .as_ref()
                        .map(|i| i.token.clone()),
                    launch_id: launch_id.map(|s| s.to_string()),
                    data_dir: self.app_paths.data_dir().to_path_buf(),
                    shared_mcp_urls,
                    shared_mcp_stdio,
                    shared_mcp_remote,
                    hub_covered_mcp_servers,
                    allowed_mcp_server_ids,
                    disable_unlisted_mcp_servers,
                    skill_mount_paths: {
                        let mut paths = skill_mount_paths_for_profile(
                            resolved_profile.as_ref(),
                            &self.app_paths.builtin_skills_dir(),
                            workspace_skill_mount_root.as_deref(),
                        );
                        if let Some(mount) = &library_skill_mount {
                            paths.push(mount.dir.to_string_lossy().into_owned());
                        }
                        paths
                    },
                    workspace_mcp_servers: workspace_mcp_servers.clone(),
                };

                log_launch_stage(
                    launch_id,
                    Some(&session_id),
                    cli_tool,
                    runtime_kind,
                    launch_trace_started_at,
                    "launch.config.begin",
                    "started",
                );
                let mut result = adapter.build_command(&ctx)?;
                for notice in cc_cli_adapters::launch_notices::take(&session_id) {
                    warn!(
                        session_id = %session_id,
                        cli_tool = cli_tool.as_id(),
                        kind = notice.kind,
                        reason = notice.reason,
                        "{}",
                        notice.message
                    );
                    if let Some(emitter) = self.emitter.read().as_ref() {
                        let _ = emitter.emit(
                            EV::TERMINAL_LAUNCH_WARNING,
                            serde_json::json!({
                                "kind": notice.kind,
                                "reason": notice.reason,
                                "message": notice.message,
                                "sessionId": session_id,
                                "launchId": launch_id,
                                "projectPath": project_path,
                                "cliTool": cli_tool.as_id(),
                                "runtimeKind": runtime_kind,
                            }),
                        );
                    }
                }
                log_launch_stage(
                    launch_id,
                    Some(&session_id),
                    cli_tool,
                    runtime_kind,
                    launch_trace_started_at,
                    "launch.config.end",
                    "ok",
                );
                if matches!(cli_tool, CliTool::Pi | CliTool::Omp)
                    && provider_plan.mode == ProviderMode::Managed
                {
                    if let Some(agent_root) = result
                        .env_inject
                        .get(cc_cli_adapters::PI_CODING_AGENT_DIR_ENV)
                    {
                        self.inject_managed_pi_skills(Path::new(agent_root));
                    } else {
                        warn!(session_id = %session_id, "managed Pi-family launch did not provide an isolated agent root");
                    }
                }
                log_launch_stage(
                    launch_id,
                    Some(&session_id),
                    cli_tool,
                    runtime_kind,
                    launch_trace_started_at,
                    "launch.executable.resolved",
                    "ok",
                );
                if provider_plan.mode == ProviderMode::Managed {
                    result
                        .env_remove
                        .extend(provider_conflict_env_remove.iter().cloned());
                    result.env_remove.sort();
                    result.env_remove.dedup();
                }
                env_vars.extend(result.env_inject);
                // 用户填的环境变量（供应商 + 账号两层）优先于适配器自动注入的同名变量。
                env_vars.extend(provider_custom_vars.clone());
                (result.command, result.args, result.env_remove)
            };
            (cwd, cmd, cmd_args, cmd_env_remove, None)
        };
        let launch_claude = cli_tool != CliTool::None;
        let ssh_auth_runtime = if ssh_remote_command.is_some() {
            None
        } else {
            self.prepare_ssh_auth_runtime(ssh)?
        };

        // 创建 PTY
        debug!(
            session_id = %session_id,
            command = %command,
            cwd = %cwd.display(),
            launch_claude,
            "create_session: spawning PTY"
        );
        let command_for_log = command.clone();
        let cwd_for_log = cwd.display().to_string();
        let launch_started_at = std::time::SystemTime::now();
        let rollout_cwds = if let Some(wsl) = wsl {
            let mut paths: Vec<String> = wsl_rollout_cwd.clone().into_iter().collect();
            if let Some(workspace_remote_path) = wsl
                .workspace_remote_path
                .as_deref()
                .filter(|path| !path.trim().is_empty())
            {
                paths.push(workspace_remote_path.to_string());
            }
            if !wsl.remote_path.trim().is_empty()
                && !paths.iter().any(|path| path == &wsl.remote_path)
            {
                paths.push(wsl.remote_path.clone());
            }
            paths
        } else if ssh.is_none() {
            vec![local_cwd.to_string()]
        } else {
            Vec::new()
        };

        // resume 启动诊断上下文：会话短时间内退出时输出取证 WARN
        // （绑定的 resume id 失效会表现为 CLI 启动即报错退出）。
        // 命令行经脱敏（token 掩码 + prompt 截断）后才允许进日志。
        let resume_diag = resume_id.map(|rid| {
            let redacted = cc_cli_adapters::redact_args_for_log(&args).join(" ");
            let mut command_line = format!("{} {}", command, redacted);
            if command_line.chars().count() > 500 {
                command_line = command_line.chars().take(500).collect();
            }
            (rid.to_string(), cli_tool.as_id().to_string(), command_line)
        });

        #[cfg(windows)]
        let (pty_cwd, pty_command, pty_args) =
            if windows_codex::should_bootstrap(is_local_launch, cli_tool, &cwd) {
                info!(
                    session_id = %session_id,
                    cwd = %cwd.display(),
                    "create_session: Codex non-ASCII cwd — direct launch with -C \
                     (ConPTY root = codex.exe; replaces the broken wrapper chain)"
                );
                let (cwd_override, args) = windows_codex::rewrite_with_cd_arg(args, &cwd);
                (cwd_override, command, args)
            } else {
                (cwd.clone(), command, args)
            };

        #[cfg(not(windows))]
        let (pty_cwd, pty_command, pty_args) = (cwd.clone(), command, args);

        // 资源策略随会话启动一次性下发（docs/71）：让窗格里的 cargo/rg 抢不过 UI。
        let mut resource_policy = self
            .settings_service
            .get_settings()
            .terminal
            .resource_policy();
        // W5：Job 内存**通知**水位 = 百分比 × 物理内存，只对本机进程树有意义
        // （WSL 根是 wsl.exe、SSH 没有本机进程）。0% = 关。
        let job_memory_emit_ctx: Arc<std::sync::OnceLock<JobMemoryEmitContext>> =
            Arc::new(std::sync::OnceLock::new());
        let on_job_memory_notify = if ssh.is_none() && wsl.is_none() {
            resource_policy.memory_notify_bytes = SessionResourcePolicy::memory_notify_bytes_for(
                performance_settings.job_memory_notify_percent,
                crate::models::performance_settings::total_memory_bytes(),
            );
            resource_policy.memory_notify_bytes.map(|_| {
                self.job_memory_notify_callback(
                    session_id.clone(),
                    Arc::clone(&job_memory_emit_ctx),
                )
            })
        } else {
            None
        };

        let config = PtyConfig {
            cols,
            rows,
            cwd: pty_cwd,
            command: pty_command,
            args: pty_args,
            env: env_vars,
            env_remove,
            resource_policy,
            on_job_memory_notify,
        };

        log_launch_stage(
            launch_id,
            Some(&session_id),
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.command.final",
            "ok",
        );
        self.ensure_launch_active(launch_id, "launch.pty.begin")?;
        log_launch_stage(
            launch_id,
            Some(&session_id),
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.pty.begin",
            "started",
        );
        // SSH 会话不参与生产者暂停：同主机多终端共享一个 ssh2 Session，停读一个
        // channel 会阻塞共享传输拖垮其他终端；且 keepalive 只在 read() 的 WouldBlock
        // 分支里发（15s），park 超时即掉线。改由有界通道整段丢弃 + desync 兜底。
        let is_ssh_session = ssh.is_some() && ssh_remote_command.is_some();
        let spawn_attempt = match (ssh, ssh_remote_command.as_ref()) {
            (Some(connection), Some((remote_command, secret_env))) => spawn_ssh_terminal(
                &self.ssh_connection_service,
                SshTerminalConfig {
                    connection,
                    remote_command,
                    secret_env,
                    cols,
                    rows,
                },
            ),
            _ => spawn_pty(config),
        };
        let spawn_result = match spawn_attempt {
            Ok(result) => {
                info!(
                    session_id = %session_id,
                    command = %command_for_log,
                    launch_claude,
                    "create_session: terminal spawned successfully"
                );
                log_launch_stage(
                    launch_id,
                    Some(&session_id),
                    cli_tool,
                    runtime_kind,
                    launch_trace_started_at,
                    "launch.pty.spawned",
                    "ok",
                );
                result
            }
            Err(e) => {
                log_launch_stage(
                    launch_id,
                    Some(&session_id),
                    cli_tool,
                    runtime_kind,
                    launch_trace_started_at,
                    "launch.failed",
                    "pty.spawn",
                );
                error!(
                    session_id = %session_id,
                    command = %command_for_log,
                    cwd = %cwd_for_log,
                    err = %e,
                    "create_session: PTY spawn FAILED"
                );
                wsl_codex::cleanup_session_mcp_configs(self.app_paths.data_dir(), &session_id);
                return Err(e);
            }
        };
        let mut pending_wsl_pi_state_cleanup =
            PendingWslManagedPiStateCleanup::new(managed_wsl_pi_state_cleanup.clone());
        if let Err(error) = self.ensure_launch_active(launch_id, "launch.pty.spawned") {
            let _ = spawn_result.process.kill();
            wsl_codex::cleanup_session_mcp_configs(self.app_paths.data_dir(), &session_id);
            return Err(error);
        }
        // 会话期间所有事件/记录统一用解析后的发行版（见 resolved_wsl_distro 注释）。
        let effective_wsl_distro =
            resolved_wsl_distro.or_else(|| wsl.and_then(|w| w.distro.clone()));
        // Claude 发号成功：广播确定性 resume id（后端监听写 launch_history 并转发前端）
        if let Some(ref issued) = issued_session_id {
            let _ = emitter.emit(
                EV::TERMINAL_RESUME_ID_DETECTED,
                serde_json::json!({
                    "sessionId": session_id,
                    "resumeSessionId": issued,
                    "source": "issued",
                    "cliTool": cli_tool.as_id(),
                    "runtimeKind": runtime_kind,
                    "launchId": launch_id,
                    "projectPath": project_path,
                    "workspacePath": workspace_path,
                    "wslDistro": effective_wsl_distro.clone(),
                }),
            );
        }

        // 策略下发结果进状态（docs/45：只 warn 等于静默降级）。SSH 为 None，不写条目。
        // WSL：Job 管的只是 wsl.exe 壳，真正的配额是 Linux 侧 scope——以它的结果为准。
        if let Some(outcome) = wsl_scope_outcome
            .as_ref()
            .or(spawn_result.policy_outcome.as_ref())
        {
            let mut status = ResourcePolicyStatus::from_outcome(outcome, &resource_policy);
            if matches!(wsl_scope_outcome, Some(PolicyOutcome::Applied)) {
                // scope 真的建起来了：cgroup 读数可用，Applied 也要把限了什么说出来。
                status.wsl_scope = true;
                status.reason = wsl_scope_summary.clone();
            }
            self.resource_policy_store
                .write()
                .insert(session_id.clone(), status);
        }

        let process = spawn_result.process;
        let mut launch_guard =
            launch_threads::LaunchThreadGuard::new(self, &session_id, process.clone());
        // Unstarted reader/writer handles must drop before the guard closes ConPTY.
        let mut reader = spawn_result.reader;
        let writer = spawn_result.writer;
        let writer_tx = spawn_terminal_writer(session_id.clone(), writer)
            .map_err(|error| launch_threads::spawn_error("writer", error))?;
        let read_writer_tx = writer_tx.clone();

        // 状态追踪
        let status = Arc::new(Mutex::new(SessionStatus::Active));
        let _ = job_memory_emit_ctx.set(JobMemoryEmitContext {
            status: Arc::clone(&status),
            pid: process.pid(),
            runtime_kind: runtime_kind.to_string(),
            wsl_distro: effective_wsl_distro.clone(),
        });
        let hook_updated_at = Arc::new(Mutex::new(None));
        let exit_code = Arc::new(Mutex::new(None));
        let last_output_at = Arc::new(Mutex::new(Instant::now()));
        let cancelled = Arc::new(AtomicBool::new(false));
        let output_buffer = Arc::new(Mutex::new(OutputBuffer::with_size(
            LIVE_OUTPUT_MAX_LINES,
            LIVE_OUTPUT_MAX_BYTES,
            cols,
            rows,
        )));
        // replay 上限跟随用户的 scrollback 设置：把 scrollback 调到 50k 行的用户
        // 不该在 attach/desync 重建时被 8MB 的硬编码窗口白白截史。
        let replay_buffer = Arc::new(Mutex::new(ReplayBuffer::new(live_replay_max_bytes(
            self.settings_service.get_settings().terminal.scrollback,
        ))));
        if let Ok(mut replay) = replay_buffer.lock() {
            replay.record_geometry(cols, rows);
        }
        let paste_ready = Arc::new(AtomicBool::new(false));
        let output_flow = Arc::new(if is_ssh_session {
            OutputFlowGate::disabled()
        } else {
            OutputFlowGate::new()
        });
        output_flow.attach_session_id(&session_id);
        let reader_watch = Arc::new(ReaderIoWatch::new());

        // sanitize 可开关兜底（默认关闭 — dwFlags=0 应该解决了根本问题）
        #[cfg(windows)]
        let disable_sanitize = self
            .settings_service
            .get_settings()
            .terminal
            .disable_conpty_sanitize
            .unwrap_or(true);

        // 保存 PID 用于 reader 线程状态推送
        let session_pid = process.pid();
        // 为等待线程 clone 一份 process 引用
        let process_for_wait = Arc::clone(&process);
        let wait_pi_managed_state_cleanup = managed_pi_state_cleanup.clone();
        let wait_wsl_pi_state_cleanup = managed_wsl_pi_state_cleanup.clone();

        // 保存会话
        let mut register = || -> Result<()> {
            // Cancellation and registration use one lock order so a timeout racing this block
            // either consumes the marker here or observes and kills the inserted session.
            let mut cancelled_launches = self
                .cancelled_launches
                .lock()
                .map_err(|_| anyhow!("cancelled launches lock poisoned"))?;
            if launch_id.is_some_and(|id| cancelled_launches.remove(id).is_some()) {
                drop(cancelled_launches);
                let _ = process.kill();
                return Err(anyhow::Error::new(launch_cancelled_error(
                    launch_id,
                    "launch.session.register",
                )));
            }
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("sessions lock poisoned"))?;
            sessions.insert(
                session_id.clone(),
                TerminalSession {
                    launch_id: launch_id.map(str::to_string),
                    project_path: project_path.to_string(),
                    runtime_kind: runtime_kind.to_string(),
                    wsl_distro: effective_wsl_distro.clone(),
                    cli_tool,
                    process: Arc::clone(&process),
                    writer_tx: writer_tx.clone(),
                    status: status.clone(),
                    hook_updated_at: hook_updated_at.clone(),
                    exit_code: exit_code.clone(),
                    last_output_at: last_output_at.clone(),
                    cancelled: cancelled.clone(),
                    output_buffer: output_buffer.clone(),
                    replay_buffer: replay_buffer.clone(),
                    paste_ready: paste_ready.clone(),
                    output_flow: output_flow.clone(),
                    reader_watch: reader_watch.clone(),
                    managed_pi_state_cleanup: managed_pi_state_cleanup.clone(),
                    managed_wsl_pi_state_cleanup: managed_wsl_pi_state_cleanup.clone(),
                },
            );
            pending_pi_managed_state_cleanup.disarm();
            pending_wsl_pi_state_cleanup.disarm();
            Ok(())
        };
        let registered = match publisher {
            Some(publish) => publish(&session_id, &mut register),
            None => register(),
        };
        if let Err(error) = registered {
            if let Ok(mut sessions) = self.sessions.lock() {
                sessions.remove(&session_id);
            }
            if let Some(cleanup) = managed_pi_state_cleanup.as_ref() {
                cleanup.cleanup();
            }
            if let Some(cleanup) = managed_wsl_pi_state_cleanup.as_ref() {
                cleanup.cleanup();
            }
            // No reader/wait owner has started yet. Roll back this unpublished child only.
            // The launch guard kills and reaps this child without allocating another thread.
            drop(reader);
            return Err(error);
        }
        log_launch_stage(
            launch_id,
            Some(&session_id),
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.session.registered",
            "ok",
        );
        // 会话已登记：之后由会话退出 / 关闭撤网关路由。
        redact_route.disarm();

        // 启动输出批量合并线程（减少 IPC 事件频率，防止 WKWebView 主线程死锁）
        // 策略：≥16KB 或固定截止时间刷出；普通输出 16ms，键盘交互期间 2ms。
        // 每个 chunk 附带 ReplayBuffer 记账的 end seq（同一字节流同一计数，M3b-2）；
        // 合批时取批内最后一个 chunk 的 end seq，emit 是整数个 read-chunk 拼接，
        // 前端见到的任何 endSeq 必落 chunk 边界。
        // 有界兜底（B-1）：生产者暂停是主机制，正常情况下根本触不到这个上限；
        // 它只在 pause 被关掉、对端无回执能力、或洪流快过闸门反应时兜底。容量与
        // WS 层对齐（ws_emitter.rs SESSION_CHANNEL_CAPACITY = 256）。
        //
        // **发送端必须 try_send 而非阻塞 send**：reader 线程一旦阻塞在 send() 里就
        // 看不到 cancelled（terminal_service.rs 循环顶部才检查），kill 会话会挂起。
        let (batch_tx, batch_rx) =
            std::sync::mpsc::sync_channel::<(String, Option<u64>)>(OUTPUT_BATCH_CHANNEL_CAPACITY);
        let batch_emitter = emitter.clone();
        let batch_sid = session_id.clone();
        let batch_flow = output_flow.clone();
        let batch_thread = crate::pty::thread::spawn_named("cc-panes-pty-batch", move || {
            const BATCH_SIZE_THRESHOLD: usize = 16384; // 16KB

            // 只有**真正发出去**的批才计 in-flight（B-5）。emit 返回 Err 时字节根本
            // 没到前端（例如 Windows webview 恢复期 emits 被挂起），照样记账就是
            // 凭空造出一笔永远等不到 ACK 的债，Stage 3 的闸门会据此把生产者永久暂停。
            let note_emitted = |flow: &OutputFlowGate, emitted: bool, end_seq: Option<u64>| {
                if emitted {
                    flow.note_sent(end_seq);
                }
            };

            let mut batch = String::with_capacity(BATCH_SIZE_THRESHOLD);
            let mut batch_end_seq: Option<u64> = None;
            let mut batch_clock = output_batch_clock::OutputBatchClock::default();
            loop {
                match batch_rx.recv_timeout(batch_clock.wait(Instant::now())) {
                    Ok((data, end_seq)) => {
                        batch_clock.note_data(Instant::now());
                        batch.push_str(&data);
                        batch_end_seq = end_seq;
                        // 排空通道中已有的数据
                        while let Ok((more, more_seq)) = batch_rx.try_recv() {
                            batch.push_str(&more);
                            batch_end_seq = more_seq;
                            if batch.len() >= BATCH_SIZE_THRESHOLD {
                                break;
                            }
                        }
                        // 达到大小阈值则立即刷出；击键回显也走这条快路，不必等满
                        // 16ms 窗口——回显延迟是用户直接可感知的（Orca
                        // src/main/ipc/pty.ts:2681-2682 同款判据）。
                        if batch.len() >= BATCH_SIZE_THRESHOLD
                            || batch_flow.is_interactive_echo(batch.len())
                            || batch_clock.due(Instant::now())
                        {
                            let end_seq = batch_end_seq.take();
                            let emitted =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    batch_emitter
                                        .emit(
                                            EV::TERMINAL_OUTPUT,
                                            serde_json::to_value(&TerminalOutput {
                                                session_id: batch_sid.clone(),
                                                data: std::mem::take(&mut batch),
                                                end_seq,
                                                geometry: batch_flow.take_geometry(),
                                            })
                                            .unwrap_or_default(),
                                        )
                                        .is_ok()
                                }))
                                .unwrap_or(false);
                            note_emitted(&batch_flow, emitted, end_seq);
                            batch = String::with_capacity(BATCH_SIZE_THRESHOLD);
                            batch_clock.clear();
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        // 超时：刷出累积的数据（保证低吞吐场景下数据不滞留）
                        if !batch.is_empty() {
                            let end_seq = batch_end_seq.take();
                            let emitted =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    batch_emitter
                                        .emit(
                                            EV::TERMINAL_OUTPUT,
                                            serde_json::to_value(&TerminalOutput {
                                                session_id: batch_sid.clone(),
                                                data: std::mem::take(&mut batch),
                                                end_seq,
                                                geometry: batch_flow.take_geometry(),
                                            })
                                            .unwrap_or_default(),
                                        )
                                        .is_ok()
                                }))
                                .unwrap_or(false);
                            note_emitted(&batch_flow, emitted, end_seq);
                            batch = String::with_capacity(BATCH_SIZE_THRESHOLD);
                        }
                        batch_clock.clear();
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        // 读取线程退出，刷出残留数据
                        if !batch.is_empty() {
                            let end_seq = batch_end_seq.take();
                            let emitted =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    batch_emitter
                                        .emit(
                                            EV::TERMINAL_OUTPUT,
                                            serde_json::to_value(&TerminalOutput {
                                                session_id: batch_sid.clone(),
                                                data: batch,
                                                end_seq,
                                                geometry: batch_flow.take_geometry(),
                                            })
                                            .unwrap_or_default(),
                                        )
                                        .is_ok()
                                }))
                                .unwrap_or(false);
                            note_emitted(&batch_flow, emitted, end_seq);
                        }
                        break;
                    }
                }
            }
        })
        .map_err(|error| launch_threads::spawn_error("output batcher", error))?;

        // Codex 会话：从 PTY 输出的 OSC 标题序列捕获确定性 thread-id
        // （配合 build_command 注入的 tui.terminal_title=["...","thread-id"]）
        let mut osc_capture = (cli_tool == CliTool::Codex).then(|| {
            osc_resume_capture::OscResumeCapture::new(
                osc_resume_capture::OscCaptureContext {
                    session_id: session_id.clone(),
                    runtime_kind: runtime_kind.to_string(),
                    launch_id: launch_id.map(str::to_string),
                    project_path: project_path.to_string(),
                    workspace_path: workspace_path.map(str::to_string),
                    wsl_distro: effective_wsl_distro.clone(),
                    rollout_cwds,
                    launch_started_at,
                    rollout_fallback: resume_id.is_none() && ssh.is_none(),
                    codex_home: login_account_dir.clone(),
                },
                emitter.clone(),
            )
        });

        // Cursor：无 OSC/issued id，后台扫 ~/.cursor/chats meta.json 落 resume id。
        // resume 路径已有 id 时不扫（避免把同 cwd 新 chat 绑到旧会话）。
        let _cursor_chat_capture =
            (cli_tool == CliTool::Cursor && resume_id.is_none() && ssh.is_none()).then(|| {
                cursor_chat_capture::CursorChatCapture::start(
                    cursor_chat_capture::CursorChatCaptureContext {
                        session_id: session_id.clone(),
                        runtime_kind: runtime_kind.to_string(),
                        launch_id: launch_id.map(str::to_string),
                        project_path: project_path.to_string(),
                        workspace_path: workspace_path.map(str::to_string),
                        wsl_distro: effective_wsl_distro.clone(),
                        launch_started_at,
                        capture_cwd: Some(
                            wsl_rollout_cwd
                                .clone()
                                .unwrap_or_else(|| local_cwd.to_string()),
                        ),
                    },
                    emitter.clone(),
                )
            });

        // Freehand：无发号 / OSC 标题，后台扫 $FREEHAND_HOME/sessions/*/session.json 落 resume id。
        // 只做本机（WSL 会话在发行版的 ~/.freehand 下，v1 不采集）；resume 路径已有 id 时不扫。
        if cli_tool == CliTool::Freehand
            && resume_id.is_none()
            && ssh.is_none()
            && runtime_kind == "local"
        {
            freehand_session_capture::start(
                freehand_session_capture::FreehandSessionCaptureContext {
                    session_id: session_id.clone(),
                    launch_id: launch_id.map(str::to_string),
                    project_path: project_path.to_string(),
                    workspace_path: workspace_path.map(str::to_string),
                    launch_started_at,
                    capture_cwd: local_cwd.to_string(),
                },
                emitter.clone(),
            );
        }

        // 启动读取线程（含状态检测 + UTF-8 安全）
        let sid = session_id.clone();
        let read_emitter = emitter.clone();
        let read_status = status.clone();
        let read_hook_updated_at = hook_updated_at.clone();
        let read_last_output = last_output_at.clone();
        let read_cancelled = cancelled.clone();
        let read_notifier = notifier.clone();
        let _settings_svc = settings_service.clone();
        let read_output_buffer = output_buffer.clone();
        let read_replay_buffer = replay_buffer.clone();
        let read_paste_ready = paste_ready.clone();
        let read_output_flow = output_flow.clone();
        let read_watch = reader_watch.clone();
        // 每会话只警告一次：队列满往往是连续的，逐 chunk 打日志会把日志刷爆。
        let read_desync_warned = Arc::new(AtomicBool::new(false));
        let reader_pid = session_pid;
        let read_ssh_auth_runtime = ssh_auth_runtime.clone();
        // 阶段 2.8：把状态机引用 clone 进 read 线程，用于"ANSI 推断降级"判定
        let read_machines = self.state_machine.clone();
        // F5：OSC 9;4 徽章旁路存储 clone 进 read 线程（Progress 信号落盘点）
        let read_osc_store = Arc::clone(&self.osc_progress_store);
        let read_policy_store = Arc::clone(&self.resource_policy_store);
        let read_memory_store = Arc::clone(&self.job_memory_warning_store);
        let read_runtime_kind = runtime_kind.to_string();
        let read_wsl_distro = effective_wsl_distro.clone();
        let osc_status = read_status.clone();
        let osc_hook_at = read_hook_updated_at.clone();
        let osc_notifier = read_notifier.clone();
        // OSC 7501 按 PTY 的 CLI 限定来源（任何程序都能吐出这个格式）。
        let read_osc7501_scope =
            osc_state_detect::Osc7501Scope::for_cli_tool(&self.cli_registry, cli_tool.as_id());
        // 自报终端状态的 CLI 才把一轮的开始 / 结束转给桌面；有 hook 的走 HTTP，不重复报。
        let osc_reports_turns = self
            .cli_registry
            .get(cli_tool.as_id())
            .is_some_and(|adapter| adapter.terminal_state().is_some());
        let osc_fallback = std::sync::LazyLock::new(move || {
            osc_fallback_state_machine(osc_status, osc_hook_at, osc_notifier, osc_reports_turns)
        });
        let reader_thread = crate::pty::thread::spawn_named("cc-panes-pty-reader", move || {
            let _reader_scope = read_watch.reader_scope();
            let mut buf = [0u8; 4096];
            let prev_status = Mutex::new(SessionStatus::Active);
            // 连续确认计数（issue #61）：Codex 强判据需连续 2 个 chunk 复现，
            // 单个 chunk 或弱提示不改变状态，也不触发 WaitingInput 通知。
            let mut codex_waiting_strong_streak = 0u8;
            let mut idle_output_streak = IdleOutputStreak::default();
            let mut unsolicited_output_streak = IdleOutputStreak::default();
            let mut utf8_carry: Vec<u8> = Vec::new();
            let mut first_output = true;
            let mut last_emitted_status = SessionStatus::Active;
            let mut last_status_emit_time = Instant::now();
            // busy-loop 检测：每秒 read 次数超过阈值则警告
            let mut read_count: u64 = 0;
            let mut read_window_start = Instant::now();
            #[cfg(windows)]
            let mut sanitize_state = WindowsOutputSanitizeState::default();
            let mut osc_detector = osc_state_detect::OscStateDetector::new().with_osc7501_scope(
                read_osc7501_scope,
            );
            let mut csi_mode_detector = csi_mode_detect::CsiModeDetector::new();
            loop {
                if read_cancelled.load(Ordering::Relaxed) {
                    break;
                }
                read_watch.processing("flow-control");
                // 生产者暂停（B-1）：水位超标时停在这里不调 read()，PTY 内核缓冲
                // 填满后刷屏的子进程阻塞在自己的 write() 上——被自己的输出限速。
                // 内部保证不会永久卡：ACK 排空、失效超时、cancelled 三条都能放行。
                // SSH 会话拿到的是 disabled gate，这里直接穿过（见 OutputFlowGate 模块注释）。
                if read_output_flow.park_if_paused(&read_cancelled) == ParkOutcome::Stalled {
                    // 连续多轮失效超时 = 回执链路已死（前端崩了 / 消息丢了 /
                    // WebView 卡死）。只靠失效超时会退化成"每 5 秒放一小口"的
                    // 龟速终端；发 desync 让前端丢弃画面从快照重建，链路顺带复位。
                    warn!(
                        "[pty-read] session={} delivery stalled ({}s without acks); \
                         signalling desync so the pane rebuilds from snapshot",
                        sid,
                        PRODUCER_PAUSE_FAILSAFE.as_secs() * FAILSAFE_TIMEOUTS_BEFORE_DESYNC
                    );
                    let _ = read_emitter
                        .emit(EV::TERMINAL_DESYNC, serde_json::json!({ "sessionId": sid }));
                }
                if read_cancelled.load(Ordering::Relaxed) {
                    break;
                }
                read_watch.mark_attempt();
                let read_result = reader.read(&mut buf);
                read_watch.mark_returned(matches!(&read_result, Ok(n) if *n > 0));
                match read_result {
                    Ok(0) => {
                        warn!(
                            "[pty-read] session={} read returned Ok(0), breaking loop \
                             (read_count={} in {}ms)",
                            sid,
                            read_count,
                            read_window_start.elapsed().as_millis()
                        );
                        break;
                    }
                    Ok(n) => {
                        // busy-loop 检测
                        read_count += 1;
                        if read_count.is_multiple_of(500) {
                            let elapsed = read_window_start.elapsed();
                            if elapsed.as_secs() < 2 {
                                warn!(
                                    "[pty-read] session={} potential busy-loop: {} reads in {}ms \
                                     (last chunk={} bytes)",
                                    sid,
                                    read_count,
                                    elapsed.as_millis(),
                                    n
                                );
                            }
                            // 重置窗口
                            read_count = 0;
                            read_window_start = Instant::now();
                        }

                        // 首次输出诊断日志（含 hex），用于排查前端事件注册竞态
                        if first_output {
                            let hex: String = buf[..n]
                                .iter()
                                .map(|b| format!("{:02x}", b))
                                .collect::<Vec<_>>()
                                .join(" ");
                            info!(
                                "[pty-read] session={} first output: {} bytes, hex=[{}]",
                                sid, n, hex
                            );
                            first_output = false;
                        }
                        #[cfg(windows)]
                        let output_bytes = &sanitize_windows_output(
                            &buf[..n],
                            &mut sanitize_state,
                            disable_sanitize,
                        );
                        #[cfg(not(windows))]
                        let output_bytes = &buf[..n];

                        if output_bytes.is_empty() {
                            continue;
                        }

                        // UTF-8 安全处理
                        let data = match utf8_safe_process(output_bytes, &mut utf8_carry) {
                            Some(s) => s,
                            None => continue,
                        };

                        // 再次检查取消标志，避免 emit 已死 session 的事件
                        if read_cancelled.load(Ordering::Relaxed) {
                            break;
                        }

                        read_watch.processing("osc-capture");
                        // Codex OSC 标题捕获（done 后仅一次原子读，开销可忽略）
                        if let Some(capture) = osc_capture.as_mut() {
                            capture.scan(&data);
                        }

                        read_watch.processing("terminal-modes");
                        csi_mode_detector.process(data.as_bytes(), |signal| match signal {
                            csi_mode_detect::CsiModeSignal::PasteReady(ready) => {
                                read_paste_ready.store(ready, Ordering::Release);
                            }
                            csi_mode_detect::CsiModeSignal::AlternateBufferExited => {
                                read_paste_ready.store(false, Ordering::Release);
                            }
                        });

                        // OSC 状态信号（in-band 通道）：hook 的 terminalSequence 标记、
                        // shell 集成的 133 命令边界、OSC 9 通知、OSC 9;4 进度。
                        // 状态类信号汇入状态机（与 HTTP hook 通道在
                        // on_event_with_channel 内跨通道去重）；Progress 走独立
                        // 旁路存储，**不进状态机**（F5.1），所以处理不被 sm 门控——
                        // OSC-only CLI（无 hook）也要能显示进度徽章。
                        // A PTY can outlive many daemon host terms. Never retain a previous
                        // term's listener set in the reader or waiter.
                        let read_state_machine = read_machines.lock().ok().and_then(|slot| slot.clone());
                        osc_detector.process(data.as_bytes(), |signal| {
                            apply_osc_progress_signal(&read_osc_store, &sid, &signal);
                            apply_osc_signal(read_state_machine.as_ref().unwrap_or_else(|| &osc_fallback), &sid, signal);
                        });

                        read_watch.processing("status-inference");
                        // 更新状态（先记下距上一段输出的间隔，供无人触发输出的判定用）
                        let since_prev_output = {
                            let mut ts = read_last_output.lock().unwrap_or_else(|e| {
                                warn!("last_output_at lock poisoned, using fallback value");
                                e.into_inner()
                            });
                            let now = Instant::now();
                            let since = now.saturating_duration_since(*ts);
                            *ts = now;
                            since
                        };

                        // 推断状态
                        let (raw_inferred, strong_waiting) = infer_status_with_strength(&data);
                        let raw_strong_waiting = raw_inferred == SessionStatus::WaitingInput && strong_waiting;
                        let inferred = stabilize_codex_waiting_status(
                            cli_tool,
                            raw_inferred,
                            raw_strong_waiting,
                            &mut codex_waiting_strong_streak,
                        );
                        let inferred = gate_unsolicited_busy(
                            *read_status.lock().unwrap_or_else(|e| e.into_inner()),
                            inferred,
                            since_prev_output,
                            read_output_flow.input_within(UNSOLICITED_INPUT_WINDOW),
                            &mut unsolicited_output_streak,
                            Instant::now(),
                        );
                        // 阶段 2.8：hook 在 30s 内活跃时，ANSI 推断仅作"无变更"兜底，
                        // 不覆盖 SessionStateMachine 维护的细分 status（Thinking / ToolRunning /
                        // Compacting / WaitingInput / Error / Idle）。
                        let hook_active = read_state_machine
                            .as_ref()
                            .and_then(|sm| sm.seconds_since_last_hook(&sid))
                            .map(|secs| secs < 30)
                            .unwrap_or(false);
                        if release_hook_idle_on_sustained_output(
                            &read_status,
                            &read_hook_updated_at,
                            &mut idle_output_streak,
                            Instant::now(),
                        ) {
                            debug!(session_id = %sid, "hook idle guard released by sustained output");
                        }
                        let (new_status, hook_active) = update_pty_status(
                            &read_status,
                            &read_hook_updated_at,
                            hook_active,
                            inferred,
                            Instant::now(),
                        );

                        // 检测状态变更并触发通知
                        // 阶段 2.8：hook 主导时不再由 PTY 触发 WaitingInput 通知（hook 自己上报更准）。
                        // 弱判据（`?` 结尾/裸 `>`/shell 提示符）只改徽章不弹通知：grok 这类
                        // TUI 底栏常驻 `>`，每次重绘都翻出一次伪边沿，曾造成 1-2 分钟一张的
                        // 「需要你输入」通知洪水。
                        // Codex 的连续确认已在写入状态前完成；因此通知看到的 WaitingInput
                        // 一定来自稳定强提示，而不是单个 TUI 重绘 chunk。
                        let strong_waiting =
                            new_status == SessionStatus::WaitingInput && raw_strong_waiting;
                        if !hook_active {
                            let mut prev = prev_status.lock().unwrap_or_else(|e| {
                                warn!("prev_status lock poisoned, using fallback value");
                                e.into_inner()
                            });
                            if *prev != SessionStatus::WaitingInput
                                && new_status == SessionStatus::WaitingInput
                                && strong_waiting
                            {
                                read_notifier.notify_waiting_input(&sid);
                            }
                            *prev = new_status;
                        }

                        // 追加到原始 VT 回放缓冲区，并取 push 后的 pushed_seq 作为
                        // 本 chunk 的 end seq——seq 必须与 ReplayBuffer 记账同源
                        // （同一字节流同一计数），锁失败时不产 seq（None）。
                        read_watch.processing("replay-buffer");
                        let chunk_end_seq = match read_replay_buffer.lock() {
                            Ok(mut replay) => {
                                replay.push(&data);
                                Some(replay.pushed_seq)
                            }
                            Err(_) => None,
                        };

                        read_watch.processing("text-buffer");
                        // 追加到纯文本输出缓冲区
                        if let Ok(mut buf) = read_output_buffer.lock() {
                            buf.push(&data);
                        }

                        // 发送到批量合并线程（替代直接 emit，降低 IPC 频率）。
                        //
                        // try_send 而非 send：阻塞在这里的 reader 看不到 cancelled
                        // （循环顶部才检查），kill 会话会挂起。队列满时**整段丢弃
                        // 并发 desync**——绝不掐断 VT 序列中段（同 ws_emitter 契约）。
                        // 字节已进 ReplayBuffer，前端走 snapshot 重放补齐。
                        read_watch.processing("batch-send");
                        // Only SSH authentication needs this additional text view.
                        let normalized_prompt = read_ssh_auth_runtime
                            .as_ref()
                            .map(|_| normalize_prompt_text(&data));
                        match batch_tx.try_send((data, chunk_end_seq)) {
                            Ok(()) => {}
                            Err(std::sync::mpsc::TrySendError::Full(_)) => {
                                if !read_desync_warned.swap(true, Ordering::Relaxed) {
                                    warn!(
                                        "[pty-read] session={} output batch channel full; \
                                         skipping chunk and signalling desync (capacity={})",
                                        sid, OUTPUT_BATCH_CHANNEL_CAPACITY
                                    );
                                }
                                let _ = read_emitter.emit(
                                    EV::TERMINAL_DESYNC,
                                    serde_json::json!({ "sessionId": sid }),
                                );
                            }
                            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                                warn!(session_id = %sid, "[pty-read] batcher disconnected; reader stopping");
                                break;
                            }
                        }

                        if let (Some(runtime), Some(normalized_prompt)) =
                            (read_ssh_auth_runtime.as_ref(), normalized_prompt)
                        {
                            if let Ok(mut runtime) = runtime.lock() {
                                runtime.prompt_buffer.push_str(&normalized_prompt);
                                if runtime.prompt_buffer.len() > 512 {
                                    // keep_from 是字节偏移；SSH MOTD/中文 banner 含多字节
                                    // 字符时可能落在字符中间，drain 非字符边界会 panic
                                    // 并毒化本锁。向后对齐到最近的字符边界（最多多丢 3B）。
                                    let mut keep_from = runtime.prompt_buffer.len() - 512;
                                    while keep_from < runtime.prompt_buffer.len()
                                        && !runtime.prompt_buffer.is_char_boundary(keep_from)
                                    {
                                        keep_from += 1;
                                    }
                                    runtime.prompt_buffer.drain(..keep_from);
                                }
                                let last_line = runtime
                                    .prompt_buffer
                                    .rsplit('\n')
                                    .next()
                                    .map(|line| line.trim_end().to_string());
                                if let Some(last_line) = last_line {
                                    if !runtime.auto_response_sent
                                        && looks_like_ssh_password_prompt(&last_line)
                                    {
                                        let password =
                                            ssh_password_response(&runtime.saved_password);
                                        if write_via_writer_tx(&read_writer_tx, password).is_ok() {
                                            runtime.auto_response_sent = true;
                                            runtime.prompt_buffer.clear();
                                        }
                                    }
                                }
                            }
                        }

                        read_watch.processing("status-emit");
                        // 发送状态事件（节流：仅在 status 变化或距上次发射 ≥2s 时发射）
                        let now_instant = Instant::now();
                        let status_changed = new_status != last_emitted_status;
                        let time_elapsed = now_instant.duration_since(last_status_emit_time)
                            >= std::time::Duration::from_secs(2);

                        if status_changed || time_elapsed {
                            let status_for_emit = new_status;
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                let now_ms = current_epoch_millis();
                                let _ = read_emitter.emit(
                                    EV::TERMINAL_STATUS,
                                    serde_json::to_value(build_session_status_info(
                                        sid.clone(),
                                        status_for_emit,
                                        now_ms,
                                        Some(reader_pid),
                                        None,
                                        read_state_machine.as_ref(),
                                        Some(&read_osc_store),
                                        Some(&read_policy_store),
                                        Some(&read_memory_store),
                                        Some(read_runtime_kind.as_str()),
                                        read_wsl_distro.as_deref(),
                                    ))
                                    .unwrap_or_default(),
                                );
                            }));
                            last_emitted_status = new_status;
                            last_status_emit_time = now_instant;
                        }
                    }
                    Err(e) => {
                        warn!(
                            "[pty-read] session={} read error: {} (read_count={} in {}ms)",
                            sid,
                            e,
                            read_count,
                            read_window_start.elapsed().as_millis()
                        );
                        break;
                    }
                }
            }
            // 收尾 flush：sanitize/utf8 两级 carry 可能还扣着最后一次 read 切断的
            // 序列尾（会话末尾 / read 瞬断）。不 flush 会在 ReplayBuffer 与实时流
            // 里留字节空洞——跨重启交接后洞后的续段丢头，前端 ground 态当正文打印。
            let mut carry_tail: Vec<u8> = Vec::new();
            #[cfg(windows)]
            carry_tail.extend_from_slice(&sanitize_state.carry);
            carry_tail.extend_from_slice(&utf8_carry);
            if !carry_tail.is_empty() {
                let tail = decode_terminal_output(&carry_tail);
                if !tail.is_empty() {
                    let chunk_end_seq = match read_replay_buffer.lock() {
                        Ok(mut replay) => {
                            replay.push(&tail);
                            Some(replay.pushed_seq)
                        }
                        Err(_) => None,
                    };
                    if let Ok(mut buf) = read_output_buffer.lock() {
                        buf.push(&tail);
                    }
                    let _ = batch_tx.try_send((tail, chunk_end_seq));
                }
            }
            // reader 线程退出时 batch_tx 被 drop，触发 batcher 线程的 Disconnected 分支
        }).map_err(|error| launch_threads::spawn_error("reader", error))?;

        // 启动等待线程
        let sid = session_id.clone();
        let wait_emitter = emitter;
        let exit_status = status;
        let wait_notifier = notifier;
        let sessions_for_wait = Arc::clone(&self.sessions);
        let dead_buffers_for_wait = Arc::clone(&self.dead_buffers);
        let cold_replay_suppressed_for_wait = Arc::clone(&self.cold_replay_suppressed);
        let input_mutexes_for_wait = Arc::clone(&self.input_mutexes);
        let wait_paste_ready = paste_ready;
        let wait_output_flow = output_flow;
        let wait_pid = session_pid;
        let wait_resume_diag = resume_diag;
        let wait_output_buffer = output_buffer.clone();
        let wait_exit_code = exit_code.clone();
        let wait_spawned_at = Instant::now();
        let wait_data_dir = self.app_paths.data_dir().to_path_buf();
        let wait_machines = self.state_machine.clone();
        // F5：徽章旁路存储 clone 进 wait 线程（退出时清条目 + 最终状态注入）
        let wait_osc_store = Arc::clone(&self.osc_progress_store);
        let wait_policy_store = Arc::clone(&self.resource_policy_store);
        let wait_memory_store = Arc::clone(&self.job_memory_warning_store);
        let wait_runtime_kind = runtime_kind.to_string();
        let wait_wsl_distro = effective_wsl_distro.clone();
        let wait_app_paths = self.app_paths.clone();
        // 原生 CLI 缺失判定（WSL）所需的上下文：发号的 resume id 要随告警一起带回
        // app 侧写墓碑，否则 launch_history 里留着一个从未存在过的会话 id，重启恢复
        // 会拿它去 `claude --resume`。
        let wait_is_wsl = wsl.is_some();
        let wait_cli_tool_id = cli_tool.as_id().to_string();
        let wait_launch_id = launch_id.map(str::to_string);
        let wait_issued_resume_id = issued_session_id.clone();
        crate::pty::thread::spawn_named("cc-panes-pty-wait", move || {
            let waited_exit_code = match process_for_wait.wait() {
                Ok(status) => Some(status.code().unwrap_or(-1)),
                Err(error) => { warn!(%error, session_id = %sid, "PTY wait failed; no exit proof available"); None }
            };
            let process_exit_code = waited_exit_code.unwrap_or(-1);
            // Closing the ConPTY master signals EOF while the reader is still draining.
            // The final exit event follows every queued output event.
            wait_output_flow.release();
            process_for_wait.close_output();
            if reader_thread.join().is_err() {
                warn!(session_id = %sid, "PTY reader failed before output drained");
            }
            if batch_thread.join().is_err() {
                warn!(session_id = %sid, "PTY output batcher failed before exit");
            }
            if let Ok(mut stored_exit_code) = wait_exit_code.lock() {
                *stored_exit_code = waited_exit_code;
            }
            info!(session_id = %sid, exit_code = process_exit_code, "PTY process exited");
            if let Some(cleanup) = wait_pi_managed_state_cleanup.as_ref() {
                cleanup.cleanup();
            }
            if let Some(cleanup) = wait_wsl_pi_state_cleanup.as_ref() {
                cleanup.cleanup();
            }

            // resume 启动失败取证：resume 会话在 120s 内退出（ConPTY exit code 不可靠，
            // 时间窗 + 错误特征匹配是主信号）。tail 可能含用户 prompt/模型输出，
            // 仅在命中错误特征或非零退出时记录，且限 20 行。
            if let Some((resume_id, cli_tool_id, command_line)) = wait_resume_diag.as_ref() {
                let elapsed = wait_spawned_at.elapsed();
                if process_exit_code != 0 || elapsed < std::time::Duration::from_secs(120) {
                    let tail = wait_output_buffer
                        .lock()
                        .map(|buf| buf.get_recent(20))
                        .unwrap_or_default();
                    let joined = tail.join("\n").to_lowercase();
                    let matched_pattern = [
                        "no conversation found",
                        "session not found",
                        "cannot resume",
                        "not found in",
                        "error",
                    ]
                    .iter()
                    .find(|pattern| joined.contains(*pattern))
                    .copied();
                    let include_tail = matched_pattern.is_some() || process_exit_code != 0;
                    warn!(
                        session_id = %sid,
                        resume_id = %resume_id,
                        cli_tool = %cli_tool_id,
                        exit_code = process_exit_code,
                        elapsed_ms = elapsed.as_millis() as u64,
                        matched_pattern = ?matched_pattern,
                        command = %command_line,
                        tail = ?include_tail.then_some(tail),
                        "resume session exited shortly after launch (heuristic; manual quit also triggers this)"
                    );
                    // 失败画面不进冷重放（必须在下方 terminal-exit 之前登记：daemon 收到
                    // exit 就同步落盘 .output）。否则下次重启会把这句报错当「Session
                    // restored」原样重放，而它根本不是对话内容。
                    if should_suppress_cold_replay(matched_pattern, elapsed) {
                        if let Ok(mut suppressed) = cold_replay_suppressed_for_wait.lock() {
                            suppressed.insert(sid.clone(), Instant::now());
                        }
                        info!(
                            session_id = %sid,
                            matched_pattern = ?matched_pattern,
                            "resume failure output excluded from cold replay"
                        );
                    }
                    // resume 失败可见化（docs/86 A4）：此前只有上面这条后端 WARN，
                    // 前端零提示，表现为「标签一闪即空」。判据比 WARN 更窄——
                    // 必须命中错误特征，手动退出（exit 0 无错误输出）不误报。
                    if matched_pattern.is_some() {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let _ = wait_emitter.emit(
                                EV::TERMINAL_LAUNCH_WARNING,
                                serde_json::json!({
                                    "kind": "resumeLaunchFailed",
                                    "sessionId": sid.clone(),
                                    "resumeId": resume_id,
                                    "cliTool": cli_tool_id,
                                    "exitCode": process_exit_code,
                                    "matchedPattern": matched_pattern,
                                }),
                            );
                        }));
                    }
                }
            }

            // 原生 CLI 缺失（WSL）：解析前置块只找到 Windows shim 时打固定标记后
            // `exit 127`。主判据是输出尾部的标记行；exit code 只作佐证——实测 127 经
            // scope/wsl.exe 转发到这里已是 1，不能拿它当信号，也不设时间窗（Ctrl+C、
            // 慢启动后立刻退出都会落进时间窗）。告警带上发号的 resume id，app 侧据此
            // 写墓碑 + 把这次启动记成 failed（重启恢复不再把它算作 resumed）。
            if wait_is_wsl {
                let tail = wait_output_buffer
                    .lock()
                    .map(|buf| buf.get_recent(40))
                    .unwrap_or_default();
                if let Some(missing_cli) = wsl_codex::detect_native_cli_missing(&tail) {
                    let fix_hint = wsl_codex::native_cli_install_hint(&missing_cli);
                    warn!(
                        session_id = %sid,
                        cli_tool = %wait_cli_tool_id,
                        missing_cli = %missing_cli,
                        distro = ?wait_wsl_distro,
                        exit_code = process_exit_code,
                        issued_resume_id = ?wait_issued_resume_id,
                        "WSL launch failed: no native Linux CLI on PATH (marker matched)"
                    );
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let _ = wait_emitter.emit(
                            EV::TERMINAL_LAUNCH_WARNING,
                            serde_json::json!({
                                "kind": "nativeCliMissing",
                                "sessionId": sid.clone(),
                                "launchId": wait_launch_id,
                                "cliTool": wait_cli_tool_id,
                                "missingCli": missing_cli,
                                "runtimeKind": wait_runtime_kind,
                                "wslDistro": wait_wsl_distro,
                                "exitCode": process_exit_code,
                                "reason": "native-cli-missing",
                                "issuedResumeId": wait_issued_resume_id,
                                "fixHint": fix_hint,
                            }),
                        );
                    }));
                }
            }

            // 标记为已退出
            wait_paste_ready.store(false, Ordering::Release);
            // 拆除释放（B-1）：进程自己结束时 reader 可能正 park 着——它在等 ACK，
            // 而没人会再来 ACK，于是要空等一整个失效窗口才发现 PTY 已关。放行让它
            // 立刻走到 read() 拿到 EOF 并退出循环。
            wait_output_flow.release();
            {
                let mut s = exit_status.lock().unwrap_or_else(|e| {
                    warn!("exit_status lock poisoned, using fallback value");
                    e.into_inner()
                });
                *s = SessionStatus::Exited;
            }
            let wait_state_machine = wait_machines.lock().ok().and_then(|slot| slot.clone());
            if let Some(sm) = wait_state_machine.as_ref() {
                sm.force_exited(&sid);
            }
            // F5：会话结束清掉徽章旁路条目，最终状态 emit 自然带 None
            wait_osc_store.write().remove(&sid);
            wait_policy_store.write().remove(&sid);
            wait_memory_store.write().remove(&sid);

            let archive_lines = wait_output_buffer.lock().map(|buffer| buffer.get_recent(0));
            if let Ok(lines) = archive_lines {
                if let Err(error) = output_archive::persist(&wait_app_paths, &sid, &lines, waited_exit_code) {
                    warn!(session_id = %sid, %error, "failed to archive completed terminal output");
                }
            } else {
                warn!(session_id = %sid, "cannot archive terminal output: buffer lock poisoned");
            }
            // 发送退出通知
            wait_notifier.notify_session_exited(&sid, process_exit_code);
            wait_notifier.cleanup_session(&sid);

            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = wait_emitter.emit(
                    EV::TERMINAL_EXIT,
                    serde_json::to_value(&TerminalExit {
                        session_id: sid.clone(),
                        exit_code: process_exit_code,
                    })
                    .unwrap_or_default(),
                );
            }));

            // 发送最终状态
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = wait_emitter.emit(
                    EV::TERMINAL_STATUS,
                    serde_json::to_value(build_session_status_info(
                        sid.clone(),
                        SessionStatus::Exited,
                        current_epoch_millis(),
                        Some(wait_pid),
                        Some(process_exit_code),
                        wait_state_machine.as_ref(),
                        Some(&wait_osc_store),
                        Some(&wait_policy_store),
                        Some(&wait_memory_store),
                        Some(wait_runtime_kind.as_str()),
                        wait_wsl_distro.as_deref(),
                    ))
                    .unwrap_or_default(),
                );
            }));

            // 延迟清理会话：等待读取线程完成后移除 session，
            // 防止僵尸会话永久驻留在 HashMap 中
            // 自然退出也要清理 per-session 输入锁，否则长期运行下每个已退出
            // 会话都会残留一个 Arc<Mutex<()>>（此前仅 kill() 清理）。
            if let Ok(mut input_mutexes) = input_mutexes_for_wait.lock() {
                input_mutexes.remove(&sid);
            }
            crate::services::redact_gateway::RedactGateway::global().release_session(&sid);
            if let Ok(mut sessions) = sessions_for_wait.lock() {
                // 移除前保存 output_buffer 到 dead_buffers，供事后读取
                if let Some(session) = sessions.remove(&sid) {
                    let exit_code = Arc::clone(&session.exit_code);
                    // 会话退出后仍保留足够输出供用户回看，5 分钟后清理。
                    if let Ok(mut buf) = session.output_buffer.lock() {
                        buf.shrink(DEAD_OUTPUT_MAX_LINES, DEAD_OUTPUT_MAX_BYTES);
                    }
                    if let Ok(mut replay) = session.replay_buffer.lock() {
                        replay.shrink(DEAD_REPLAY_MAX_BYTES);
                    }
                    if let Ok(mut dead) = dead_buffers_for_wait.lock() {
                        dead.insert(
                            sid.clone(),
                            DeadBufferEntry {
                                output_buffer: session.output_buffer,
                                replay_buffer: session.replay_buffer,
                                created_at: Instant::now(),
                                exit_code,
                                pid: Some(wait_pid),
                                last_output_at: current_epoch_millis(),
                            },
                        );
                    }
                }
            }
            wsl_codex::cleanup_session_mcp_configs(&wait_data_dir, &sid);
        }).map_err(|error| launch_threads::spawn_error("process waiter", error))?;
        launch_guard.disarm();

        log_launch_stage(
            launch_id,
            Some(&session_id),
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.ready",
            "ok",
        );
        info!(session_id = %session_id, project = %project_path, launch_claude, "Terminal session created");
        Ok(create_session_outcome(session_id, false, &provider_plan))
    }

    fn ensure_launch_active(&self, launch_id: Option<&str>, stage: &str) -> Result<()> {
        let Some(launch_id) = launch_id.filter(|value| !value.trim().is_empty()) else {
            return Ok(());
        };
        let cancelled = self
            .cancelled_launches
            .lock()
            .map_err(|_| anyhow!("cancelled launches lock poisoned"))?
            .remove(launch_id)
            .is_some();
        if !cancelled {
            return Ok(());
        }
        warn!(
            launch_id,
            stage, "terminal launch cancelled before session became ready"
        );
        Err(anyhow::Error::new(launch_cancelled_error(
            Some(launch_id),
            stage,
        )))
    }

    fn reserve_launch(&self, launch_id: Option<&str>) -> Result<Option<LaunchReservation<'_>>> {
        let Some(launch_id) = launch_id.filter(|value| !value.trim().is_empty()) else {
            return Ok(None);
        };
        let launch_id = launch_id.trim();
        let mut active_launches = self
            .active_launches
            .lock()
            .map_err(|_| anyhow!("active launches lock poisoned"))?;
        if active_launches.contains(launch_id) {
            return Err(anyhow::Error::new(AppError::coded_with_params(
                "LAUNCH_DUPLICATE",
                format!("A terminal launch with id '{launch_id}' is already active"),
                HashMap::from([(String::from("launchId"), launch_id.to_string())]),
            )));
        }
        let sessions = self
            .sessions
            .lock()
            .map_err(|_| anyhow!("sessions lock poisoned"))?;
        if sessions
            .values()
            .any(|session| session.launch_id.as_deref() == Some(launch_id))
        {
            return Err(anyhow::Error::new(AppError::coded_with_params(
                "LAUNCH_DUPLICATE",
                format!("A terminal session for launch id '{launch_id}' already exists"),
                HashMap::from([(String::from("launchId"), launch_id.to_string())]),
            )));
        }
        active_launches.insert(launch_id.to_string());
        Ok(Some(LaunchReservation {
            active_launches: &self.active_launches,
            launch_id: launch_id.to_string(),
        }))
    }

    /// Cancel a launch before or after it has registered its session. The cancellation marker and
    /// session lookup use the same lock order as registration, closing the late-response race.
    pub fn cancel_launch(&self, launch_id: &str) -> AppResult<()> {
        let launch_id = launch_id.trim();
        if launch_id.is_empty() {
            return Ok(());
        }

        let session_ids = {
            let mut cancelled_launches = self
                .cancelled_launches
                .lock()
                .map_err(|_| AppError::from("cancelled launches lock poisoned"))?;
            let cutoff = Instant::now() - Duration::from_secs(300);
            cancelled_launches.retain(|_, created_at| *created_at >= cutoff);
            cancelled_launches.insert(launch_id.to_string(), Instant::now());

            let sessions = self
                .sessions
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            let session_ids = sessions
                .iter()
                .filter(|(_, session)| session.launch_id.as_deref() == Some(launch_id))
                .map(|(session_id, _)| session_id.clone())
                .collect::<Vec<_>>();
            if !session_ids.is_empty() {
                cancelled_launches.remove(launch_id);
            }
            session_ids
        };

        for session_id in session_ids {
            match self.kill_with_reason(&session_id, KillReason::LaunchTimeout) {
                Ok(()) | Err(AppError::NotFound(_)) => Ok(()),
                Err(error) => Err(error),
            }?;
        }
        Ok(())
    }

    pub fn find_session_id_by_launch_id(&self, launch_id: &str) -> Option<String> {
        if launch_id.trim().is_empty() {
            return None;
        }
        let sessions = self.sessions.lock().ok()?;
        sessions.iter().find_map(|(session_id, session)| {
            (session.launch_id.as_deref() == Some(launch_id)).then(|| session_id.clone())
        })
    }

    /// 目标是否是跑 TUI composer 的 CLI agent（而非纯 shell）。
    ///
    /// 会话查不到时返回 `false`：宁可退回原行为，也不要凭空给未知目标加括号粘贴。
    fn session_runs_tui_composer(&self, session_id: &str) -> bool {
        self.sessions
            .lock()
            .ok()
            .and_then(|sessions| sessions.get(session_id).map(|s| s.cli_tool))
            .is_some_and(|cli_tool| cli_tool != CliTool::None)
    }

    pub fn is_paste_ready(&self, session_id: &str) -> AppResult<bool> {
        let sessions = self
            .sessions
            .lock()
            .map_err(|_| AppError::from("sessions lock poisoned"))?;
        let session = sessions
            .get(session_id)
            .ok_or_else(|| AppError::from(format!("Session not found: {session_id}")))?;
        Ok(session.paste_ready.load(Ordering::Acquire))
    }

    /// 获取所有会话状态
    ///
    /// 附带清理过期 dead_buffers（搭便车，前端周期性调用此方法）
    pub fn get_all_status(&self) -> Result<Vec<SessionStatusInfo>> {
        // 主动清理过期 dead_buffers（>5 分钟），防止内存泄漏
        if let Ok(mut dead) = self.dead_buffers.lock() {
            dead.retain(|_, entry| entry.created_at.elapsed().as_secs() < 300);
        }
        if let Ok(mut suppressed) = self.cold_replay_suppressed.lock() {
            suppressed.retain(|_, at| at.elapsed().as_secs() < 300);
        }

        let sessions = self
            .sessions
            .lock()
            .map_err(|_| anyhow!("sessions lock poisoned"))?;
        Ok(sessions
            .iter()
            .map(|(id, session)| {
                let status = *session.status.lock().unwrap_or_else(|e| e.into_inner());
                let elapsed = session
                    .last_output_at
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .elapsed();

                // 基于时间的状态修正
                // 阶段 2.8：8s 超时降级仅作用于 PTY 推断出的 legacy Active，
                // 不覆盖 ToolRunning/Compacting/WaitingInput/Error/Idle/Exited
                // （这些状态由 hook 主导，由状态机定夺）。
                let adjusted_status = match status {
                    SessionStatus::Active if elapsed.as_secs() > 8 => SessionStatus::Idle,
                    other => other,
                };

                build_session_status_info(
                    id.clone(),
                    adjusted_status,
                    current_epoch_millis().saturating_sub(elapsed.as_millis() as u64),
                    Some(session.process.pid()),
                    session
                        .exit_code
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .to_owned(),
                    self.state_machine
                        .lock()
                        .ok()
                        .and_then(|guard| guard.as_ref().cloned())
                        .as_ref(),
                    Some(&self.osc_progress_store),
                    Some(&self.resource_policy_store),
                    Some(&self.job_memory_warning_store),
                    Some(session.runtime_kind.as_str()),
                    session.wsl_distro.as_deref(),
                )
            })
            .collect())
    }

    /// 获取单个会话状态；退出后 5 分钟内可从 dead buffer 查询最终状态。
    pub fn get_session_status(&self, session_id: &str) -> Result<Option<SessionStatusInfo>> {
        if let Ok(sessions) = self.sessions.lock() {
            if let Some(session) = sessions.get(session_id) {
                let status = *session.status.lock().unwrap_or_else(|e| e.into_inner());
                let elapsed = session
                    .last_output_at
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .elapsed();
                let adjusted_status = match status {
                    SessionStatus::Active if elapsed.as_secs() > 8 => SessionStatus::Idle,
                    other => other,
                };
                return Ok(Some(build_session_status_info(
                    session_id.to_string(),
                    adjusted_status,
                    current_epoch_millis().saturating_sub(elapsed.as_millis() as u64),
                    Some(session.process.pid()),
                    session
                        .exit_code
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .to_owned(),
                    self.state_machine
                        .lock()
                        .ok()
                        .and_then(|guard| guard.as_ref().cloned())
                        .as_ref(),
                    Some(&self.osc_progress_store),
                    Some(&self.resource_policy_store),
                    Some(&self.job_memory_warning_store),
                    Some(session.runtime_kind.as_str()),
                    session.wsl_distro.as_deref(),
                )));
            }
        }

        let mut dead = self
            .dead_buffers
            .lock()
            .map_err(|_| anyhow!("dead_buffers lock poisoned"))?;
        dead.retain(|_, entry| entry.created_at.elapsed().as_secs() < 300);
        Ok(dead.get(session_id).map(|entry| {
            build_session_status_info(
                session_id.to_string(),
                SessionStatus::Exited,
                entry.last_output_at,
                entry.pid,
                entry
                    .exit_code
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .to_owned(),
                self.state_machine
                    .lock()
                    .ok()
                    .and_then(|guard| guard.as_ref().cloned())
                    .as_ref(),
                Some(&self.osc_progress_store),
                Some(&self.resource_policy_store),
                Some(&self.job_memory_warning_store),
                None,
                None,
            )
        }))
    }

    /// 对运行中的会话重新下发资源策略（正常 / 让路 / 效率模式）。
    ///
    /// 结果写入 `resource_policy_store` 并立即推一次 TERMINAL_STATUS，前端据此显示
    /// "已降级：原因"。会话不存在 → `NotFound`（daemon 路由映射 404）。
    pub fn set_resource_policy(
        &self,
        session_id: &str,
        policy: SessionResourcePolicy,
    ) -> AppResult<ResourcePolicyStatus> {
        let (process, status, pid, runtime_kind, wsl_distro) = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            let Some(session) = sessions.get(session_id) else {
                return Err(AppError::NotFound(format!(
                    "Session not found: {session_id}"
                )));
            };
            let status = *session.status.lock().unwrap_or_else(|e| e.into_inner());
            (
                Arc::clone(&session.process),
                status,
                session.process.pid(),
                session.runtime_kind.clone(),
                session.wsl_distro.clone(),
            )
        };
        let outcome = match process.set_resource_policy(&policy) {
            Ok(outcome) => outcome,
            Err(error) => PolicyOutcome::degraded(error.to_string()),
        };
        let mut result = ResourcePolicyStatus::from_outcome(&outcome, &policy);
        {
            let mut store = self.resource_policy_store.write();
            // 三态重下发只改 Job；Linux 侧 scope 还在，`wsl_scope` 必须保留，否则
            // 资源管理器一按"让路"WSL 会话的 cgroup 读数就消失。
            if let Some(previous) = store.get(session_id) {
                result.wsl_scope = previous.wsl_scope;
            }
            store.insert(session_id.to_string(), result.clone());
        }
        info!(
            session_id,
            outcome = ?result.outcome,
            lower_priority = policy.lower_priority,
            eco_qos = policy.eco_qos,
            "[terminal] resource policy reapplied"
        );
        if let Some(emitter) = self.emitter.read().as_ref() {
            let _ = emitter.emit(
                EV::TERMINAL_STATUS,
                serde_json::to_value(build_session_status_info(
                    session_id.to_string(),
                    status,
                    current_epoch_millis(),
                    Some(pid),
                    None,
                    self.state_machine
                        .lock()
                        .ok()
                        .and_then(|guard| guard.as_ref().cloned())
                        .as_ref(),
                    Some(&self.osc_progress_store),
                    Some(&self.resource_policy_store),
                    Some(&self.job_memory_warning_store),
                    Some(runtime_kind.as_str()),
                    wsl_distro.as_deref(),
                ))
                .unwrap_or_default(),
            );
        }
        Ok(result)
    }

    /// 树内存已回落（调用方按 [`JobMemoryWarning::recovered_by`] 判定）：清掉越线条目、
    /// 重新武装通知水位、推一次 TERMINAL_STATUS 让徽标消失。返回是否确有条目被清。
    ///
    /// 会话不存在时也清条目（退出竞态），但不报错。
    pub fn clear_job_memory_warning(&self, session_id: &str) -> AppResult<bool> {
        let removed = self
            .job_memory_warning_store
            .write()
            .remove(session_id)
            .is_some();
        if !removed {
            return Ok(false);
        }
        let Some((process, status, pid, runtime_kind, wsl_distro)) = ({
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            sessions.get(session_id).map(|session| {
                (
                    Arc::clone(&session.process),
                    *session.status.lock().unwrap_or_else(|e| e.into_inner()),
                    session.process.pid(),
                    session.runtime_kind.clone(),
                    session.wsl_distro.clone(),
                )
            })
        }) else {
            return Ok(true);
        };
        if let Err(error) = process.rearm_job_memory_notify() {
            warn!(session_id, %error, "[terminal] job memory notify re-arm failed");
        }
        info!(session_id, "[terminal] job memory warning cleared");
        if let Some(emitter) = self.emitter.read().as_ref() {
            let _ = emitter.emit(
                EV::TERMINAL_STATUS,
                serde_json::to_value(build_session_status_info(
                    session_id.to_string(),
                    status,
                    current_epoch_millis(),
                    Some(pid),
                    None,
                    self.state_machine
                        .lock()
                        .ok()
                        .and_then(|guard| guard.as_ref().cloned())
                        .as_ref(),
                    Some(&self.osc_progress_store),
                    Some(&self.resource_policy_store),
                    Some(&self.job_memory_warning_store),
                    Some(runtime_kind.as_str()),
                    wsl_distro.as_deref(),
                ))
                .unwrap_or_default(),
            );
        }
        Ok(true)
    }

    /// 构造 Job 内存越线回调：落 `job_memory_warning_store` 并立即推一次 TERMINAL_STATUS。
    /// 在完成端口监听线程上执行，**不得**拿 `sessions` 锁之外的重锁、不得阻塞。
    fn job_memory_notify_callback(
        &self,
        session_id: String,
        emit_ctx: Arc<std::sync::OnceLock<JobMemoryEmitContext>>,
    ) -> crate::pty::JobMemoryCallback {
        let memory_store = Arc::clone(&self.job_memory_warning_store);
        let osc_store = Arc::clone(&self.osc_progress_store);
        let policy_store = Arc::clone(&self.resource_policy_store);
        let emitter = self.emitter.read().clone();
        let state_machine = self
            .state_machine
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().cloned());
        Arc::new(move |event: crate::pty::JobMemoryNotification| {
            let warning = JobMemoryWarning {
                bytes: event.bytes,
                limit_bytes: event.limit_bytes,
                at: current_epoch_millis(),
            };
            memory_store.write().insert(session_id.clone(), warning);
            warn!(
                session_id = %session_id,
                bytes = event.bytes,
                limit_bytes = event.limit_bytes,
                "[terminal] job memory notify limit exceeded (observation only, build continues)"
            );
            let (Some(emitter), Some(ctx)) = (emitter.as_ref(), emit_ctx.get()) else {
                return;
            };
            let status = *ctx.status.lock().unwrap_or_else(|e| e.into_inner());
            let _ = emitter.emit(
                EV::TERMINAL_STATUS,
                serde_json::to_value(build_session_status_info(
                    session_id.clone(),
                    status,
                    current_epoch_millis(),
                    Some(ctx.pid),
                    None,
                    state_machine.as_ref(),
                    Some(&osc_store),
                    Some(&policy_store),
                    Some(&memory_store),
                    Some(ctx.runtime_kind.as_str()),
                    ctx.wsl_distro.as_deref(),
                ))
                .unwrap_or_default(),
            );
        })
    }

    pub fn terminal_link_context(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalLinkContext>> {
        let sessions = self
            .sessions
            .lock()
            .map_err(|_| AppError::from("sessions lock poisoned"))?;
        let Some(session) = sessions.get(session_id) else {
            return Ok(None);
        };
        let status = session
            .status
            .lock()
            .map_err(|_| AppError::from("session status lock poisoned"))?;
        if status.is_terminal() {
            return Ok(None);
        }
        Ok(Some(TerminalLinkContext {
            project_path: session.project_path.clone(),
            runtime_kind: session.runtime_kind.clone(),
        }))
    }

    /// 返回所有活跃（非 Exited）session 的根 PID
    pub fn get_active_pids(&self) -> Vec<u32> {
        let sessions = match self.sessions.lock() {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        sessions
            .values()
            .filter_map(|session| {
                let status = *session.status.lock().unwrap_or_else(|e| e.into_inner());
                if status != SessionStatus::Exited {
                    Some(session.process.pid())
                } else {
                    None
                }
            })
            .collect()
    }

    /// 向终端写入数据（分块写入防止 ConPTY/ink 丢字符）
    ///
    /// 写入由每个 session 独立 writer 线程执行，避免一个假死 SSH 写入
    /// 阻塞全局 sessions 锁并拖住其他窗口。
    /// 写入前端**代答**的终端查询回复（CPR / DA / kitty keyboard / OSC 颜色）。
    ///
    /// 与用户按键的区别只有一条，但很关键：回显开着时，按键**应该**被回显，代答回复
    /// 则必须抑制——它会变成屏幕上的可见垃圾，还会进入 slave 的输入队列，污染下一个
    /// 读 stdin 的程序。所以这条路径先同步查一次 ECHO。
    ///
    /// 抑制条件是**真 cooked**（ECHO 且 ICANON）：那种模式下回复既变成屏幕垃圾、
    /// 程序又读不到（行缓冲在等换行）。只看 ECHO 不够——ECHO 开而 ICANON 关时程序
    /// 确实收得到，那里抑制就是把它正等着的回复吞掉，等于制造永久阻塞。
    ///
    /// 查不到就照写（`cooked_echo_enabled` 返回 `None`）：不拿"不知道"当"是"。
    pub fn write_reply(&self, session_id: &str, data: &str) -> Result<()> {
        if self.tty_cooked_echo(session_id) == Some(true) {
            debug!(
                session_id = %session_id,
                input = %summarize_input_bytes(data.as_bytes()),
                "terminal-input.trace service.write_reply suppressed (tty in cooked echo)"
            );
            return Ok(());
        }
        self.write_serialized(session_id, data, false)
    }

    fn tty_cooked_echo(&self, session_id: &str) -> Option<bool> {
        let process = self.sessions.lock().ok()?.get(session_id)?.process.clone();
        process.cooked_echo_enabled()
    }

    pub fn write(&self, session_id: &str, data: &str) -> Result<()> {
        self.write_serialized(session_id, data, true)
    }

    fn note_user_input(&self, session_id: &str, data: &str) {
        if data.is_empty() || matches!(data, "\x1b[I" | "\x1b[O") {
            return;
        }
        if let Ok(sessions) = self.sessions.lock() {
            if let Some(session) = sessions.get(session_id) {
                session.output_flow.note_input();
                if let Ok(mut status) = session.status.lock() {
                    if *status == SessionStatus::WaitingInput {
                        *status = SessionStatus::Active;
                        *session
                            .hook_updated_at
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = None;
                    } else if *status == SessionStatus::Idle && data.contains(['\r', '\n']) {
                        // 提交输入后释放 hook Idle 的结构化保护（见 update_pty_status）：
                        // 只有部分 hook 的场景（shell 标签里 agent 退出经 OSC 133;D 落 Idle，
                        // 之后用户在 shell 里跑别的命令）不会再有 hook 把它带离 Idle。
                        // 状态本身不改，交给后续输出推断；有 PromptBefore 的 CLI 很快被 hook 接管。
                        // 判「包含」而非「结尾」：前端 terminalInputQueue 会把回车与紧随的
                        // 焦点上报 / 后续字符拼成一次写入（如 `x\r\x1b[O`）。
                        *session
                            .hook_updated_at
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = None;
                    }
                }
            }
        }
    }

    fn write_serialized(&self, session_id: &str, data: &str, user_input: bool) -> Result<()> {
        let mutex = self
            .input_mutex_for_session(session_id)
            .map_err(|error| anyhow!(error.to_string()))?;
        let _guard = mutex
            .lock()
            .map_err(|_| anyhow!("terminal input lock poisoned"))?;
        if user_input {
            self.note_user_input(session_id, data);
        }
        self.write_unlocked(session_id, data)
    }

    fn write_unlocked(&self, session_id: &str, data: &str) -> Result<()> {
        let bytes = data.as_bytes();
        let chunks: Vec<&[u8]> = bytes.chunks(TERMINAL_WRITE_CHUNK_SIZE).collect();
        debug!(
            session_id = %session_id,
            chunk_count = chunks.len(),
            input = %summarize_input_bytes(bytes),
            "terminal-input.trace service.write"
        );
        let writer_tx = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("sessions lock poisoned"))?;
            sessions
                .get(session_id)
                .map(|session| session.writer_tx.clone())
                .ok_or_else(|| anyhow!("Session not found: {}", session_id))?
        };

        for chunk in chunks {
            // The writer acknowledgement supplies backpressure; no fixed per-chunk sleep.
            write_via_writer_tx(&writer_tx, chunk.to_vec())?;
        }
        Ok(())
    }

    fn input_mutex_for_session(&self, session_id: &str) -> AppResult<Arc<Mutex<()>>> {
        let mut mutexes = self
            .input_mutexes
            .lock()
            .map_err(|_| AppError::from("terminal input mutexes lock poisoned"))?;
        Ok(mutexes
            .entry(session_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone())
    }

    /// 原子提交一条用户消息：终端声明支持时使用 bracketed paste，否则发送原始文本；
    /// 持有输入锁等待适配延迟后，再单独发送 Enter。
    pub fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
        if text.len() > SUBMIT_TEXT_MAX_BYTES {
            // fix(H1) review: submit 文本后端限制 256KB。
            return Err(AppError::from(format!(
                "submit_to_session text must be <= {} bytes",
                SUBMIT_TEXT_MAX_BYTES
            )));
        }

        let paste_ready = self.is_paste_ready(session_id)?;
        // `paste_ready` 的含义只是「我们**观察到**了 DECSET 2004」，观察不到不等于对面
        // 不支持：Windows ConPTY 从不转发这个序列，而 dispatch_task 注入 prompt 常常
        // 发生在 TUI 刚起、还没来得及宣告之前（启动期没有任何等待 paste_ready 的逻辑，
        // 它只在进程退出时被置回 false）。
        //
        // 此时把带换行的多行文本原样写下去，每个 `\n` 到 TUI 就是一次 Enter——消息被
        // 拆成几条是轻的，**composer 里停着的用户草稿会被第一个换行直接提交出去**。
        // `submit_delay_ms` 在这条路径上只是等更久，解决的是时序，解决不了语义。
        //
        // 故判据不看「有没有观察到」，而看**目标是不是带 composer 的 TUI**：是且文本
        // 跨行，就照样包括号粘贴。纯 shell 不适用——它本就该逐行执行，包上反而会让它
        // 把 `[200~` 当字面输入。万一某个 TUI 确实不支持，最坏是屏幕上多出字面标记，
        // 比丢掉用户草稿轻得多。
        let needs_paste_guard =
            !paste_ready && text.contains('\n') && self.session_runs_tui_composer(session_id);
        let slash_command = is_native_slash_command(text);
        let wrapped_text = (!slash_command && (paste_ready || needs_paste_guard))
            .then(|| wrap_bracketed_paste(text));
        let submitted_text = wrapped_text.as_deref().unwrap_or(text);
        if needs_paste_guard {
            debug!(
                session_id = %session_id,
                "terminal-input.trace submit wrapped without observed DECSET 2004 (multiline to TUI)"
            );
        }
        let mutex = self.input_mutex_for_session(session_id)?;
        let _guard = mutex
            .lock()
            .map_err(|_| AppError::from("terminal input lock poisoned"))?;

        // fix(C2) review: 持有 per-session 锁覆盖“写文本 + sleep + 写 Enter”的完整序列。
        self.note_user_input(session_id, submitted_text);
        self.write_unlocked(session_id, submitted_text)
            .map_err(AppError::from)?;
        let delay_ms = submit_delay_ms(text.len(), paste_ready);
        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        self.note_user_input(session_id, "\r");
        self.write_unlocked(session_id, "\r")
            .map_err(AppError::from)?;
        Ok(())
    }

    /// 调整终端大小
    pub fn resize(&self, session_id: &str, cols: u16, rows: u16) -> Result<()> {
        let process = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("sessions lock poisoned"))?;
            Arc::clone(
                &sessions
                    .get(session_id)
                    .ok_or_else(|| anyhow!("Session not found: {}", session_id))?
                    .process,
            )
        };
        // A ConPTY resize/recovery may wait. It must not hold every session's lock.
        process.resize(cols, rows)?;
        if let Some(session) = self
            .sessions
            .lock()
            .map_err(|_| anyhow!("sessions lock poisoned"))?
            .get(session_id)
        {
            session
                .output_buffer
                .lock()
                .map_err(|_| anyhow!("output buffer lock poisoned"))?
                .resize(cols, rows);
            session
                .replay_buffer
                .lock()
                .map_err(|_| anyhow!("replay_buffer lock poisoned"))?
                .record_geometry(cols, rows);
            session.output_flow.note_geometry(cols, rows);
        }
        Ok(())
    }

    /// 关闭终端会话（来源未标注，reason 记为 Unknown）
    pub fn kill(&self, session_id: &str) -> AppResult<()> {
        self.kill_with_reason(session_id, KillReason::Unknown)
    }

    /// 关闭终端会话并标注 kill 来源，随 `session-killed` 事件广播
    pub fn kill_with_reason(&self, session_id: &str, reason: KillReason) -> AppResult<()> {
        self.kill_session_reporting(session_id, reason).map(|_| ())
    }

    /// Kill and confirm the process is gone (docs/123 S4: a fenced launch may only be
    /// re-dispatched once its worker is proven dead). Same teardown as
    /// [`Self::kill_with_reason`]; then the real `process.kill()` result must be Ok
    /// and the wait thread must record an exit code within `within`. Anything less
    /// is [`KillConfirmation::Unconfirmed`]. Blocking (polls the exit code).
    pub fn kill_and_confirm(
        &self,
        session_id: &str,
        reason: KillReason,
        within: Duration,
    ) -> AppResult<crate::services::KillConfirmation> {
        use crate::services::KillConfirmation;
        let (killed, exit_code) = self.kill_session_reporting(session_id, reason)?;
        if let Err(error) = killed {
            return Ok(KillConfirmation::Unconfirmed(format!(
                "process kill failed: {error}"
            )));
        }
        let deadline = Instant::now() + within;
        loop {
            if let Some(code) = *exit_code.lock().unwrap_or_else(|error| error.into_inner()) {
                return Ok(KillConfirmation::Exited(code));
            }
            if Instant::now() >= deadline {
                return Ok(KillConfirmation::Unconfirmed(format!(
                    "no exit observed within {}ms",
                    within.as_millis()
                )));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Kill teardown; returns the real `process.kill()` result and the session's
    /// exit-code slot (filled by the wait thread when the process is reaped).
    fn kill_session_reporting(
        &self,
        session_id: &str,
        reason: KillReason,
    ) -> AppResult<(anyhow::Result<()>, ExitCodeSlot)> {
        info!(session_id = %session_id, reason = %reason.as_str(), "Terminal kill requested");
        // 在 sessions lock 外 drop session，避免进程终止阻塞全局会话锁
        let session = {
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            sessions.remove(session_id)
        }; // sessions lock 在此释放
        crate::services::redact_gateway::RedactGateway::global().release_session(session_id);

        // 提前广播 kill 事件：`sessions.remove` 之后 `get_session_status` 已查不到本会话，
        // 若拖到 cleanup + `process.kill()`（Windows 杀进程树可达数百 ms）之后才 emit，
        // daemon 事件桥接的 500ms 状态轮询会抢先判定会话消失、只发静默 terminal-exit(-1)
        // 并退出 → socket 被 drop，队列里的 session-killed 永远读不到 → 标签关不掉。
        // 前端据 reason 决定关标签还是保留显示退出；输出已存入 dead_buffers，提前关标签不丢日志。
        if session.is_some() {
            if let Some(emitter) = self.emitter.read().as_ref() {
                let _ = emitter.emit(
                    EV::SESSION_KILLED,
                    serde_json::json!({ "sessionId": session_id, "reason": reason }),
                );
            }
        }

        if let Ok(mut input_mutexes) = self.input_mutexes.lock() {
            input_mutexes.remove(session_id);
        }
        // F5：kill 路径同步清徽章旁路条目（wait 线程只覆盖自然退出）
        self.osc_progress_store.write().remove(session_id);
        self.resource_policy_store.write().remove(session_id);
        self.job_memory_warning_store.write().remove(session_id);
        wsl_codex::cleanup_session_mcp_configs(self.app_paths.data_dir(), session_id);

        if let Some(session) = session {
            session.paste_ready.store(false, Ordering::Release);
            if let Ok(buffer) = session.output_buffer.lock() {
                if let Err(error) = output_archive::persist(
                    &self.app_paths,
                    session_id,
                    &buffer.get_recent(0),
                    None,
                ) {
                    warn!(session_id, %error, "failed to archive killed terminal output");
                }
            }
            // 保存 output_buffer 到 dead_buffers，供事后读取
            // 保留足够输出供用户在关闭/断连后短时间回看。
            if let Ok(mut buf) = session.output_buffer.lock() {
                buf.shrink(DEAD_OUTPUT_MAX_LINES, DEAD_OUTPUT_MAX_BYTES);
            }
            if let Ok(mut replay) = session.replay_buffer.lock() {
                replay.shrink(DEAD_REPLAY_MAX_BYTES);
            }
            if let Ok(mut dead) = self.dead_buffers.lock() {
                dead.insert(
                    session_id.to_string(),
                    DeadBufferEntry {
                        output_buffer: Arc::clone(&session.output_buffer),
                        replay_buffer: Arc::clone(&session.replay_buffer),
                        created_at: Instant::now(),
                        exit_code: Arc::clone(&session.exit_code),
                        pid: Some(session.process.pid()),
                        last_output_at: current_epoch_millis(),
                    },
                );
            }
            // 设置取消标志，通知 reader 线程停止 emit 事件
            session.cancelled.store(true, Ordering::Relaxed);
            // 拆除释放（B-1）：唤醒可能正 park 的 reader。**必须在置 cancelled 之后**
            // ——被唤醒的 reader 立刻看到取消位并退出，而不是回头再去 read() 一个
            // 正在拆的 PTY。漏掉这一步，park 中的本地 PTY 会永远卡住。
            session.output_flow.release();
            // 标记为已退出，防止等待线程在 kill 后重复发送事件
            {
                let mut s = session.status.lock().unwrap_or_else(|e| e.into_inner());
                *s = SessionStatus::Exited;
            }
            if let Some(state_machine) = self
                .state_machine
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_ref()
                .cloned()
            {
                state_machine.force_exited(session_id);
            }
            let killed = session.process.kill();
            if let Err(error) = &killed {
                warn!(session_id, %error, "process kill failed");
            }
            if let Some(cleanup) = session.managed_pi_state_cleanup.as_ref() {
                cleanup.cleanup();
            }
            if let Some(cleanup) = session.managed_wsl_pi_state_cleanup.as_ref() {
                cleanup.cleanup();
            }
            // session-killed 已在 sessions.remove 后立即广播（见上），此处不再重复 emit
            // session 在此 drop，不再持有 sessions lock
            Ok((killed, Arc::clone(&session.exit_code)))
        } else {
            // fix(H2) review: kill 缺失 session 返回 typed NotFound，由命令层判定幂等成功。
            Err(AppError::NotFound(format!(
                "Session not found: {}",
                session_id
            )))
        }
    }

    /// 该会话是否因 resume 失败而不得落盘成冷重放 `.output`。
    pub fn is_cold_replay_suppressed(&self, session_id: &str) -> bool {
        self.cold_replay_suppressed
            .lock()
            .map(|suppressed| suppressed.contains_key(session_id))
            .unwrap_or(false)
    }

    /// Enumerate caches without cloning every terminal's history into one allocation.
    /// 不含 resume 失败的会话（不落盘冷重放）。
    pub fn session_output_ids(&self) -> Vec<String> {
        let mut ids: std::collections::HashSet<String> = self
            .sessions
            .lock()
            .map(|sessions| sessions.keys().cloned().collect())
            .unwrap_or_default();
        if let Ok(dead) = self.dead_buffers.lock() {
            ids.extend(dead.keys().cloned());
        }
        ids.retain(|id| !self.is_cold_replay_suppressed(id));
        ids.into_iter().collect()
    }

    /// 获取所有活跃会话的输出缓冲区内容（用于退出时持久化）
    ///
    /// 返回 `HashMap<session_id, Vec<行>>`，包含活跃会话和 dead_buffers 中的内容。
    pub fn get_all_session_outputs(&self) -> std::collections::HashMap<String, Vec<String>> {
        let mut result = std::collections::HashMap::new();

        // 活跃会话
        if let Ok(sessions) = self.sessions.lock() {
            for (id, session) in sessions.iter() {
                if let Ok(buf) = session.output_buffer.lock() {
                    let lines = buf.get_recent(0);
                    if !lines.is_empty() {
                        result.insert(id.clone(), lines);
                    }
                }
            }
        }

        // 已退出但尚未过期的会话
        if let Ok(dead) = self.dead_buffers.lock() {
            for (id, entry) in dead.iter() {
                if !result.contains_key(id) {
                    if let Ok(buf) = entry.output_buffer.lock() {
                        let lines = buf.get_recent(0);
                        if !lines.is_empty() {
                            result.insert(id.clone(), lines);
                        }
                    }
                }
            }
        }

        result.retain(|id, _| !self.is_cold_replay_suppressed(id));
        result
    }

    /// 清理所有终端会话（应用退出时调用）
    pub fn cleanup_all(&self) {
        if let Ok(mut sessions) = self.sessions.lock() {
            let count = sessions.len();
            for (session_id, session) in sessions.drain() {
                // 先设置取消标志，通知 reader 线程停止（与 kill() 保持一致）
                session.cancelled.store(true, Ordering::Relaxed);
                // 拆除释放（B-1）：同 kill 路径——留在 park 的 reader 会拖住退出。
                session.output_flow.release();
                {
                    let mut s = session.status.lock().unwrap_or_else(|e| e.into_inner());
                    *s = SessionStatus::Exited;
                }
                let _ = session.process.kill();
                if let Some(cleanup) = session.managed_pi_state_cleanup.as_ref() {
                    cleanup.cleanup();
                }
                if let Some(cleanup) = session.managed_wsl_pi_state_cleanup.as_ref() {
                    cleanup.cleanup();
                }
                wsl_codex::cleanup_session_mcp_configs(self.app_paths.data_dir(), &session_id);
            }
            if count > 0 {
                info!("[cleanup] cleaned up {} terminal sessions", count);
            }
        }
    }

    /// 读取终端会话的最近输出（纯文本，ANSI 已剥离）
    ///
    /// 先查活跃会话与五分钟内存缓存，再读有界落盘输出（30 天/128 会话/128MiB）。
    /// `lines` 为 0 时返回缓冲区全部内容。
    pub fn get_session_output(&self, session_id: &str, lines: usize) -> Result<SessionOutput> {
        let live = self
            .sessions
            .lock()
            .map_err(|_| anyhow!("sessions lock poisoned"))?
            .get(session_id)
            .map(|session| {
                (
                    session.output_buffer.clone(),
                    session
                        .exit_code
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .is_some(),
                )
            });
        let memory = match live {
            Some(buffer) => Some(buffer),
            None => {
                let mut dead = self
                    .dead_buffers
                    .lock()
                    .map_err(|_| anyhow!("dead_buffers lock poisoned"))?;
                dead.retain(|_, entry| entry.created_at.elapsed().as_secs() < 300);
                dead.get(session_id).map(|entry| {
                    (
                        entry.output_buffer.clone(),
                        entry
                            .exit_code
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .is_some(),
                    )
                })
            }
        };
        let Some((buffer, exited)) = memory else {
            return self
                .read_archived_output(session_id, lines)?
                .ok_or_else(|| anyhow!("Session not found: {}", session_id));
        };
        let archived = match self.read_archived_output(session_id, 1) {
            Ok(output) => output,
            Err(error) => {
                warn!(session_id, %error, "archive unreadable; returning cached terminal output without retention proof");
                None
            }
        };
        // For an exited process the archive must itself be the waiter's final snapshot,
        // not the earlier snapshot of an in-progress explicit kill.
        let retained = archived
            .as_ref()
            .is_some_and(|output| !exited || output.exited == Some(true));
        let lines = buffer
            .lock()
            .map_err(|_| anyhow!("output_buffer lock poisoned"))?
            .get_recent(lines);
        Ok(SessionOutput {
            session_id: session_id.to_string(),
            lines,
            exited: Some(exited),
            retained: Some(retained),
        })
    }

    fn read_archived_output(
        &self,
        session_id: &str,
        lines: usize,
    ) -> Result<Option<SessionOutput>> {
        Ok(
            output_archive::read(&self.app_paths, session_id, lines)?.map(|output| SessionOutput {
                session_id: session_id.to_string(),
                lines: output.lines,
                exited: output.exit_code.map(|_| true),
                retained: Some(true),
            }),
        )
    }

    /// 读取终端会话的原始 VT replay 快照，用于 attach-existing 首屏恢复。
    ///
    /// 会话存在但尚无输出时返回空快照；会话不存在时返回 None。
    pub fn get_session_replay_snapshot(
        &self,
        session_id: &str,
    ) -> Result<Option<TerminalReplaySnapshot>> {
        let replay_arc = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("sessions lock poisoned"))?;
            sessions
                .get(session_id)
                .map(|session| Arc::clone(&session.replay_buffer))
        };

        let replay_arc = match replay_arc {
            Some(arc) => arc,
            None => {
                let mut dead = self
                    .dead_buffers
                    .lock()
                    .map_err(|_| anyhow!("dead_buffers lock poisoned"))?;
                dead.retain(|_, entry| entry.created_at.elapsed().as_secs() < 300);
                match dead.get(session_id) {
                    Some(entry) => Arc::clone(&entry.replay_buffer),
                    None => return Ok(None),
                }
            }
        };

        let replay = replay_arc
            .lock()
            .map_err(|_| anyhow!("replay_buffer lock poisoned"))?;
        Ok(Some(replay.snapshot()))
    }

    /// 记录前端的输出投递回执（B-5）。
    ///
    /// `processed_end_seq` 是累计值：max-merge + 夹到已发送量，所以重复投递不重复
    /// 计费、乱序不倒退、丢一条下次自愈。未知会话静默忽略——会话销毁与在途 ACK
    /// 天生会赛跑，为此报错只会在日志里刷噪音。
    pub fn ack_terminal_output(&self, session_id: &str, processed_end_seq: u64) -> AppResult<()> {
        let flow = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            sessions
                .get(session_id)
                .map(|session| Arc::clone(&session.output_flow))
        };
        if let Some(flow) = flow {
            flow.note_acked(processed_end_seq);
        }
        Ok(())
    }

    /// 只读投递水位快照。未知会话返回 `None`——诊断不能因为已经拆掉的 pane 报错。
    pub fn get_terminal_flow_diagnostics(
        &self,
        session_id: &str,
    ) -> AppResult<Option<OutputFlowDiagnostics>> {
        let snapshot = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            sessions.get(session_id).map(|session| {
                (
                    Arc::clone(&session.output_flow),
                    Arc::clone(&session.reader_watch),
                )
            })
        };
        Ok(snapshot.map(|(flow, watch)| {
            let mut diagnostics = flow.diagnostics(session_id);
            diagnostics.last_read_ok_ms_ago = watch.last_ok_ms_ago();
            diagnostics.reader_blocked_ms = watch.blocked_ms();
            diagnostics.conpty_kick_count = watch.recovery_count();
            if let Some((alive, panicked, phase, age)) = watch.lifecycle() {
                diagnostics.reader_alive = Some(alive);
                diagnostics.reader_panicked = panicked;
                diagnostics.reader_phase = Some(phase.to_string());
                diagnostics.reader_phase_age_ms = age;
            }
            diagnostics
        }))
    }

    /// scrollback 设置变更后重算所有活跃会话的 replay 上限。
    ///
    /// 调小会立刻 front-drop 到新上限（`ReplayBuffer::shrink`）；调大只抬上限，
    /// 已经淘汰掉的历史不会回来——这与用户预期一致（设置对"往后"生效）。
    pub fn apply_scrollback_setting(&self, scrollback_rows: u32) -> AppResult<()> {
        let max_bytes = live_replay_max_bytes(scrollback_rows);
        let buffers: Vec<Arc<Mutex<ReplayBuffer>>> = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            sessions
                .values()
                .map(|session| Arc::clone(&session.replay_buffer))
                .collect()
        };
        // 逐个上锁而不是攥着 sessions 锁做——replay 锁被 reader 线程高频争用，
        // 在这里嵌套持有会把整张会话表卡在洪流的节奏上。
        for buffer in buffers {
            if let Ok(mut replay) = buffer.lock() {
                replay.shrink(max_bytes);
            }
        }
        Ok(())
    }

    /// 每会话的投递水位快照（诊断用；Stage 3 的闸门与 Stage 4 的看门狗同源读它）。
    pub fn output_flow_stats(&self) -> AppResult<Vec<TerminalOutputFlowStat>> {
        let sessions = self
            .sessions
            .lock()
            .map_err(|_| AppError::from("sessions lock poisoned"))?;
        Ok(sessions
            .iter()
            .map(|(session_id, session)| TerminalOutputFlowStat {
                session_id: session_id.clone(),
                sent_seq: session.output_flow.sent_seq(),
                acked_seq: session.output_flow.acked_seq(),
                in_flight_bytes: session.output_flow.in_flight(),
                ever_acked: session.output_flow.ever_acked(),
                ack_silence_ms: session
                    .output_flow
                    .ack_silence()
                    .map(|elapsed| elapsed.as_millis() as u64),
            })
            .collect())
    }

    /// 活跃会话与 dead_buffers 双查 replay_buffer（懒清理过期条目）。
    fn find_replay_buffer(&self, session_id: &str) -> AppResult<Option<Arc<Mutex<ReplayBuffer>>>> {
        let replay_arc = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            sessions
                .get(session_id)
                .map(|session| Arc::clone(&session.replay_buffer))
        };
        if replay_arc.is_some() {
            return Ok(replay_arc);
        }
        let mut dead = self
            .dead_buffers
            .lock()
            .map_err(|_| AppError::from("dead_buffers lock poisoned"))?;
        dead.retain(|_, entry| entry.created_at.elapsed().as_secs() < 300);
        Ok(dead
            .get(session_id)
            .map(|entry| Arc::clone(&entry.replay_buffer)))
    }

    /// 存储前端上传的画面照片（M3b-1：daemon 内部存储，不裁剪 chunks）。
    ///
    /// 会话不存在（活跃 + dead 双查均未命中）返回 Err；拒收原因以
    /// `StoreCheckpointOutcome` 结构化返回而非错误。
    pub fn store_session_checkpoint(
        &self,
        session_id: &str,
        cp: TerminalCheckpoint,
    ) -> AppResult<StoreCheckpointOutcome> {
        let replay_arc = self
            .find_replay_buffer(session_id)?
            .ok_or_else(|| AppError::NotFound(format!("Session not found: {session_id}")))?;
        let mut replay = replay_arc
            .lock()
            .map_err(|_| AppError::from("replay_buffer lock poisoned"))?;
        Ok(replay.store_checkpoint(cp))
    }

    /// 需要补拍照片的活跃会话（daemon 周期扫描用，M3b-2）：
    /// 有效照片的 anchor 与 pushed_seq 差超过 `threshold_bytes`。
    /// **无照片不催**（首拍由前端边沿触发）；dead 会话不催（前端已不在看）。
    pub fn sessions_needing_checkpoint(&self, threshold_bytes: u64) -> Vec<String> {
        let replay_arcs: Vec<(String, Arc<Mutex<ReplayBuffer>>)> = match self.sessions.lock() {
            Ok(sessions) => sessions
                .iter()
                .map(|(session_id, session)| {
                    (session_id.clone(), Arc::clone(&session.replay_buffer))
                })
                .collect(),
            Err(_) => return Vec::new(),
        };
        replay_arcs
            .into_iter()
            .filter(|(_, replay_arc)| {
                replay_arc
                    .lock()
                    .map(|replay| replay.needs_checkpoint(threshold_bytes))
                    .unwrap_or(false)
            })
            .map(|(session_id, _)| session_id)
            .collect()
    }

    /// 读取 checkpoint+delta 结构化恢复快照。会话不存在时返回 None。
    pub fn get_session_recovery_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalRecoverySnapshot>> {
        let Some(replay_arc) = self.find_replay_buffer(session_id)? else {
            return Ok(None);
        };
        let replay = replay_arc
            .lock()
            .map_err(|_| AppError::from("replay_buffer lock poisoned"))?;
        Ok(Some(replay.recovery_snapshot()))
    }

    pub fn get_available_shells(&self) -> Vec<ShellInfo> {
        detect_shells()
    }

    /// POSIX shell 安全转义：单引号包裹，内部单引号用 '\'' 处理
    fn shell_escape(s: &str) -> String {
        format!("'{}'", s.replace('\'', "'\\''"))
    }

    /// 检查环境变量 key 是否符合 `^[A-Z_][A-Z0-9_]*$` 格式（白名单）
    fn is_valid_env_key(key: &str) -> bool {
        if key.is_empty() {
            return false;
        }
        let mut chars = key.chars();
        // 首字符必须是 A-Z 或 _
        match chars.next() {
            Some(c) if c.is_ascii_uppercase() || c == '_' => {}
            _ => return false,
        }
        // 后续字符必须是 A-Z, 0-9 或 _
        chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    }

    /// Managed-state directory name for the Pi family; `None` for every
    /// other CLI. The name is adapter-owned, so cleanup paths can never be
    /// pointed at a caller-supplied directory.
    fn pi_family_managed_state_dir_name(cli_tool: CliTool) -> Option<&'static str> {
        match cli_tool {
            CliTool::Pi => Some(cc_cli_adapters::PI_MANAGED_STATE_DIR_NAME),
            CliTool::Omp => Some(cc_cli_adapters::OMP_MANAGED_STATE_DIR_NAME),
            _ => None,
        }
    }

    /// Pi-family managed Providers own the complete provider environment.
    /// Remove request/shell values for every credential or endpoint variable
    /// the CLI owns before the adapter injects the selected value, so
    /// extra_env cannot bypass the adapter's endpoint and authentication
    /// validation.
    fn clear_managed_pi_environment(env_vars: &mut HashMap<String, String>, cli_tool: CliTool) {
        for key in managed_provider_conflict_env_keys(cli_tool) {
            env_vars.remove(*key);
        }
    }

    /// 新会话是否由 CC-Panes 预发确定性 session id：由 adapter 的
    /// `supports_issued_session_id` 能力决定（claude/grok = true），resume 场景不发号。
    fn should_issue_session_id(
        registry: &CliToolRegistry,
        cli_tool: CliTool,
        resume_id: Option<&str>,
    ) -> bool {
        resume_id.is_none()
            && registry
                .get(cli_tool.as_id())
                .map(|adapter| adapter.capabilities().supports_issued_session_id)
                .unwrap_or(false)
    }

    /// 拼远端启动命令。`adapter` 为 None 时是纯 shell 会话。
    ///
    /// 参数来自适配器的 `launch_args`（docs/124 launch 组），可执行名是适配器声明的**裸名**——
    /// 这里跑的是远端机器上的命令，本机解析出的路径与用户的 executable override 都不适用。
    ///
    /// `secrets_out_of_band` 为真时（应用内 SSH2 通道），供应商环境变量
    /// **不进命令行**，作为第二个返回值交给 [`spawn_ssh_terminal`] 经独立通道写进远端 0600
    /// 临时文件——否则密钥会以明文出现在远端 shell 的 argv 里，同机其他用户 `ps` 可见。
    /// 系统 ssh 回退路径没有第二条通道，只能内联（托管供应商在该路径被拒，见 create_session）。
    #[allow(clippy::too_many_arguments)]
    fn build_ssh_remote_command(
        session_id: &str,
        ssh: &SshConnectionInfo,
        adapter: Option<&dyn CliToolAdapter>,
        provider_env: &HashMap<String, String>,
        provider: Option<&CliProvider>,
        yolo_mode: bool,
        session_env: &HashMap<String, String>,
        secrets_out_of_band: bool,
        adapter_options: &HashMap<String, serde_json::Value>,
    ) -> Result<(String, Vec<(String, String)>)> {
        let mut remote_parts: Vec<String> = Vec::new();
        // 并行度：只导出五个非路径键，且用 `${K:-v}` 形式——远端 profile 已设的值优先。
        remote_parts.extend(crate::utils::perf_env::remote_export_statements(
            session_env,
            Self::shell_escape,
        ));
        let mut provider_env = provider_env.clone();
        // exec：让 CLI 进程替换掉这层 shell，命令行只在启动瞬间存在，会话期间不留在进程表里
        let mut remote_cli = "exec $SHELL -l".to_string();
        if let Some(adapter) = adapter {
            // 分层原生配置的 Codex `-c` 叶子是 SSH 唯一转发的启动选项，其余见 SSH_UNFORWARDED_OPTIONS
            let forwarded = adapter_options
                .iter()
                .filter(|(key, _)| *key == cc_cli_adapters::NATIVE_CODEX_CONFIG_OPTION)
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let input = LaunchArgsInput {
                provider,
                yolo_mode,
                ..LaunchArgsInput::new(
                    launch_args::LaunchRuntime::Ssh,
                    &ssh.remote_path,
                    &forwarded,
                )
            };
            let launch = launch_args::build_launch_args(adapter, session_id, &input)?;
            provider_env.extend(launch.env);
            remote_cli = format!("exec {}", adapter.info().executable);
            for arg in &launch.args {
                remote_cli.push(' ');
                remote_cli.push_str(&Self::shell_escape(arg));
            }
        }

        // Provider 环境变量注入（白名单 key 格式 + value 转义）
        let mut secret_env = Vec::new();
        if adapter.is_some() {
            let mut keys: Vec<&String> = provider_env.keys().collect();
            keys.sort();
            for k in keys {
                let v = &provider_env[k];
                if !Self::is_valid_env_key(k) {
                    warn!("Skipping env var with invalid key: {}", k);
                } else if secrets_out_of_band {
                    secret_env.push((k.clone(), v.clone()));
                } else {
                    remote_parts.push(format!("export {}={}", k, Self::shell_escape(v)));
                }
            }
        }

        // ~ 或 ~/ 表示 home 目录，SSH 登录默认就在 home，跳过 cd
        if ssh.remote_path != "~" && ssh.remote_path != "~/" {
            let target = cc_panes_paths::posix_cd_target(&ssh.remote_path);
            remote_parts.push(format!("cd {target}"));
        }
        remote_parts.push(remote_cli);
        Ok((remote_parts.join(" && "), secret_env))
    }

    /// 兼容旧 SSH 配置的系统 OpenSSH 回退命令。
    fn build_ssh_command(
        &self,
        ssh: &SshConnectionInfo,
        remote_command: &str,
    ) -> Result<(String, Vec<String>)> {
        let ssh_path = cached_which("ssh").map_err(|_| anyhow!("ssh not found in PATH"))?;

        let mut args = vec!["-tt".to_string()];
        append_ssh_session_options(&mut args);
        if ssh.port != 22 {
            args.extend(["-p".to_string(), ssh.port.to_string()]);
        }
        if let Some(ref id) = ssh.identity_file {
            args.extend(["-i".to_string(), id.clone()]);
        }

        let target = match &ssh.user {
            Some(user) => format!("{}@{}", user, ssh.host),
            None => ssh.host.clone(),
        };
        args.push(target);
        args.push(remote_command.to_string());

        Ok((ssh_path.to_string_lossy().into_owned(), args))
    }

    /// 获取 CLI 工具注册表
    pub fn cli_registry(&self) -> &Arc<CliToolRegistry> {
        &self.cli_registry
    }

    /// 设置 Orchestrator 连接信息（setup 阶段调用）
    pub fn set_orchestrator_info(&self, port: u16, token: String) {
        if let Ok(mut info) = self.orchestrator_info.lock() {
            *info = Some(OrchestratorInfo { port, token });
            info!("[terminal] Orchestrator info set: port={}", port);
        }
    }

    fn healthy_orchestrator_info(&self) -> Option<OrchestratorInfo> {
        let manifest_info = orchestrator_manifest::read_active_endpoint(self.app_paths.data_dir())
            .map(|(port, token)| OrchestratorInfo { port, token });
        let cached_info = self.orchestrator_info.lock().ok().and_then(|g| g.clone());
        let mut candidates = Vec::with_capacity(2);
        if let Some(info) = manifest_info {
            candidates.push(("manifest", info));
        }
        if let Some(info) = cached_info {
            let duplicate = candidates
                .iter()
                .any(|(_, existing)| existing.port == info.port && existing.token == info.token);
            if !duplicate {
                candidates.push(("cache", info));
            }
        }

        for (source, info) in candidates {
            if local_orchestrator_endpoint_reachable(info.port, self.app_paths.data_dir()) {
                if let Ok(mut guard) = self.orchestrator_info.lock() {
                    *guard = Some(info.clone());
                }
                info!(
                    source,
                    port = info.port,
                    "orchestrator endpoint is reachable; using ccpanes MCP injection"
                );
                return Some(info);
            }
            warn!(
                source,
                port = info.port,
                "orchestrator endpoint is not reachable; trying next ccpanes MCP candidate"
            );
        }

        if let Ok(mut guard) = self.orchestrator_info.lock() {
            *guard = None;
        }
        warn!("no reachable orchestrator endpoint; skipping ccpanes MCP injection");
        None
    }

    /// 注入 SessionStateMachine 引用（setup 阶段调用）。
    ///
    /// 阶段 2.8：用于 ANSI 推断降级判定 —— hook 在 30s 内有上报时，
    /// PTY 输出 ANSI 推断不再覆盖状态机维护的细分 status（Thinking/ToolRunning 等）。
    pub fn set_state_machine(&self, sm: Arc<crate::services::SessionStateMachine>) {
        if let Ok(mut guard) = self.state_machine.lock() {
            *guard = Some(sm);
            info!("[terminal] SessionStateMachine reference injected");
        }
    }

    /// Only the ending term may detach its machine. A later term may have replaced it.
    pub fn detach_state_machine(&self, sm: &Arc<crate::services::SessionStateMachine>) {
        if let Ok(mut current) = self.state_machine.lock() {
            if current
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, sm))
            {
                *current = None;
            }
        }
    }

    pub fn desktop_mcp_urls(&self) -> Option<HashMap<String, String>> {
        self.shared_mcp_url_override.read().clone()
    }

    /// 由 SessionStateMachine listener 调用，把 hook 决定的新 status 写回
    /// 该 session 的 status Mutex 并通过 `TERMINAL_STATUS` 事件推给前端。
    ///
    /// 这是端到端能通的关键：状态机内部更新后必须落到 session 上，前端才能看到。
    /// 找不到 session（已退出 / 不存在）静默忽略。
    pub fn apply_hook_status(&self, session_id: &str, new_status: SessionStatus) {
        let (pid, runtime_kind, wsl_distro) = {
            let Ok(sessions) = self.sessions.lock() else {
                return;
            };
            let Some(session) = sessions.get(session_id) else {
                return;
            };
            // 写入 status Mutex（沿用 PTY read 线程的 lock 模式）
            if let Ok(mut s) = session.status.lock() {
                *s = new_status;
                *session
                    .hook_updated_at
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            }
            (
                session.process.pid(),
                session.runtime_kind.clone(),
                session.wsl_distro.clone(),
            )
        };

        // 推给前端（仿 PTY read 线程的 emit 节流块，但这里不节流，hook 事件本身就是节点）
        if let Some(emitter) = self.emitter.read().as_ref() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = emitter.emit(
                    EV::TERMINAL_STATUS,
                    serde_json::to_value(build_session_status_info(
                        session_id.to_string(),
                        new_status,
                        current_epoch_millis(),
                        Some(pid),
                        None,
                        self.state_machine
                            .lock()
                            .ok()
                            .and_then(|guard| guard.as_ref().cloned())
                            .as_ref(),
                        Some(&self.osc_progress_store),
                        Some(&self.resource_policy_store),
                        Some(&self.job_memory_warning_store),
                        Some(runtime_kind.as_str()),
                        wsl_distro.as_deref(),
                    ))
                    .unwrap_or_default(),
                );
            }));
        }
    }

    /// 生成 Spec 注入 prompt（终端启动时调用）
    /// 成功时先 sync_tasks → 返回提示文本；失败时返回 None（不阻塞启动）
    fn generate_spec_prompt(&self, project_path: &str) -> Option<String> {
        let spec_svc = self.spec_service.lock().ok()?.as_ref()?.clone();

        // 先同步 Tasks 段
        if let Some(active) = spec_svc
            .list_specs(project_path, Some(crate::models::spec::SpecStatus::Active))
            .ok()
            .and_then(|specs| specs.into_iter().next())
        {
            if let Err(e) = spec_svc.sync_tasks(project_path, &active.id) {
                warn!("[spec] sync_tasks failed before prompt injection: {}", e);
            }
        }

        match spec_svc.get_active_spec_summary(project_path) {
            Ok(Some(summary)) => {
                let prompt = format!(
                    "This project has an active spec: \"{}\". Read the spec file at: {} ({}). \
                     Update task checkboxes in the spec file as you complete them.",
                    summary.title, summary.file_path, summary.tasks_summary,
                );
                info!("[spec] Injecting spec prompt for project: {}", project_path);
                Some(prompt)
            }
            Ok(None) => None,
            Err(e) => {
                warn!("[spec] get_active_spec_summary failed: {}", e);
                None
            }
        }
    }
}

/// 剥离 ANSI 转义序列，保留纯文本
///
/// 处理以下序列类型：
/// - CSI: `ESC[` 后跟参数字节 (0x30-0x3F)、中间字节 (0x20-0x2F)、终止字节 (0x40-0x7E)
/// - OSC: `ESC]` 后跟内容直到 ST (`ESC\`) 或 BEL (0x07)
/// - 其他双字符 ESC 序列: `ESC` + 0x40-0x5F 范围字符
fn strip_ansi_escapes(s: &str) -> String {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut result = Vec::with_capacity(len);
    let mut i = 0;

    while i < len {
        if bytes[i] == 0x1B {
            // ESC
            if i + 1 < len {
                match bytes[i + 1] {
                    b'[' => {
                        // CSI sequence: ESC[ params intermediate final
                        i += 2;
                        // 跳过参数字节 0x30-0x3F
                        while i < len && (0x30..=0x3F).contains(&bytes[i]) {
                            i += 1;
                        }
                        // 跳过中间字节 0x20-0x2F
                        while i < len && (0x20..=0x2F).contains(&bytes[i]) {
                            i += 1;
                        }
                        // 跳过终止字节 0x40-0x7E
                        if i < len && (0x40..=0x7E).contains(&bytes[i]) {
                            i += 1;
                        }
                    }
                    b']' => {
                        // OSC sequence: ESC] ... (ST or BEL)
                        i += 2;
                        while i < len {
                            if bytes[i] == 0x07 {
                                // BEL terminates OSC
                                i += 1;
                                break;
                            }
                            if bytes[i] == 0x1B && i + 1 < len && bytes[i + 1] == b'\\' {
                                // ST (ESC\) terminates OSC
                                i += 2;
                                break;
                            }
                            i += 1;
                        }
                    }
                    0x40..=0x5F => {
                        // 其他双字符 ESC 序列 (Fe sequences)
                        i += 2;
                    }
                    _ => {
                        // 未知 ESC 序列，跳过 ESC 本身
                        i += 1;
                    }
                }
            } else {
                // 末尾孤立 ESC
                i += 1;
            }
        } else {
            result.push(bytes[i]);
            i += 1;
        }
    }

    String::from_utf8_lossy(&result).to_string()
}

// A daemon has no orchestrator-owned state machine. OSC must still reach its
// status store; keep this fallback local so forwarded HTTP status remains authoritative.
fn osc_fallback_state_machine(
    status: Arc<Mutex<SessionStatus>>,
    hook_updated_at: Arc<Mutex<Option<Instant>>>,
    notifier: Arc<dyn SessionNotifier>,
    reports_turns: bool,
) -> Arc<crate::services::SessionStateMachine> {
    let machine = Arc::new(crate::services::SessionStateMachine::new());
    machine.subscribe(Arc::new(move |transition| {
        let mut current = status.lock().unwrap_or_else(|e| e.into_inner());
        *current = transition.to;
        *hook_updated_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        drop(current);
        if transition.to == SessionStatus::WaitingInput && transition.from != transition.to {
            notifier.notify_waiting_input(&transition.pty_session_id);
        }
        let signal = match transition.to {
            SessionStatus::Thinking => Some(TurnSignal::Started),
            SessionStatus::Idle if transition.interrupted => Some(TurnSignal::Interrupted),
            SessionStatus::Idle => Some(TurnSignal::Ended),
            _ => None,
        };
        if let (true, Some(signal)) = (reports_turns, signal) {
            notifier.notify_turn_signal(&transition.pty_session_id, signal);
        }
    }));
    machine
}

/// OSC 状态信号 → 状态机事件（PTY 读线程回调）。
///
/// 状态更新与前端广播由 orchestrator 注册在状态机上的 listener 完成，
/// 这里只负责映射并投递；OSC 通道不携带 task_binding_id（HTTP 通道会补）。
fn apply_osc_signal(
    sm: &Arc<crate::services::SessionStateMachine>,
    session_id: &str,
    signal: osc_state_detect::OscSignal,
) {
    use crate::services::session_state_machine::{parse_cc_pane_event_name, EventChannel};
    use cc_cli_adapters::CcPaneEvent;
    use osc_state_detect::OscSignal;

    let (event, payload) = match signal {
        OscSignal::Started { agent } => (
            CcPaneEvent::SessionInit,
            serde_json::json!({"agent": agent, "source": "osc"}),
        ),
        OscSignal::Event { name } => {
            let Some(event) = parse_cc_pane_event_name(&name) else {
                debug!(
                    session_id,
                    event = %name,
                    "unknown cc-pane event name in OSC marker, dropped"
                );
                return;
            };
            (event, serde_json::json!({"source": "osc"}))
        }
        // 133;D 只发生在 shell 标签页（launch_task 直启的 CLI 没有 shell）：
        // agent 命令结束但 shell 还活着，映射 SessionEnd 会把活会话标成
        // Exited 并触发退出通知（审阅发现）。按退出码映射为 Idle / Error。
        OscSignal::CommandExited { exit_code } => match exit_code {
            Some(code) if code != 0 => (
                CcPaneEvent::Error,
                serde_json::json!({
                    "error_type": "agent-exit",
                    "exit_code": code,
                    "source": "osc"
                }),
            ),
            _ => (
                CcPaneEvent::TurnEnd,
                serde_json::json!({"exit_code": exit_code, "source": "osc"}),
            ),
        },
        // agy 7501 idle：真进过 working 的一轮 → TurnEnd；只是启动确认框结束 → SessionInit
        // （回到「启动中」，不加 turn、不发「完成」）。两者都不洗掉已有的 Error。
        OscSignal::AgyIdle { turn_ended } => (
            if turn_ended {
                CcPaneEvent::TurnEnd
            } else {
                CcPaneEvent::SessionInit
            },
            serde_json::json!({
                "source": "osc",
                "agyIdle": true,
                crate::services::session_state_machine::INTERRUPTED_KEY: turn_ended,
                crate::services::session_state_machine::PRESERVE_ERROR_KEY: true,
            }),
        ),
        // OSC 9;4 进度是独立徽章通道（F5.1），由 apply_osc_progress_signal 落盘到
        // 旁路存储，**绝不进状态机**。这里显式吞掉，既修复非穷尽匹配，也防止
        // 未来误把 Progress 接进状态跃迁、覆盖 hook 权威。
        OscSignal::Progress { .. } => return,
    };
    sm.on_event_with_channel(session_id, &event, None, &payload, EventChannel::Osc);
}

/// Infer status and notification strength from the same ANSI-free text view.
/// Keep this on the reader: status, replay sequence and output must stay ordered.
fn infer_status_with_strength(output: &str) -> (SessionStatus, bool) {
    let clean = strip_ansi_escapes(output);
    let trimmed = clean.trim();
    let tail_lower = terminal_tail_lower(trimmed, 2048);
    let line = trimmed.lines().last().unwrap_or_default().trim();
    let explicit_wait = cursor_agent_waiting_input(&tail_lower);
    let confirmation = line.ends_with("[Y/n]") || line.ends_with("[y/N]");
    // Preserve the existing priority: explicit waiting > tool > thinking > prompt.
    let status = if explicit_wait {
        SessionStatus::WaitingInput
    } else if cursor_agent_tool_running(&tail_lower) {
        SessionStatus::ToolRunning
    } else if cursor_agent_thinking(&tail_lower) {
        SessionStatus::Thinking
    } else if confirmation
        || line.ends_with('?')
        || ["$", "#", ">", "❯", "λ", "PS>", ">>>", "..."]
            .iter()
            .any(|prompt| line.ends_with(prompt))
    {
        SessionStatus::WaitingInput
    } else {
        SessionStatus::Active
    };
    (status, explicit_wait || confirmation)
}

#[cfg(test)]
fn infer_status(output: &str) -> SessionStatus {
    infer_status_with_strength(output).0
}

/// Only explicit approvals notify; weak shell/TUI prompts only update the badge.
#[cfg(test)]
fn inferred_waiting_is_strong(output: &str) -> bool {
    infer_status_with_strength(output).1
}

/// Codex 会频繁按原始 PTY chunk 局部重绘。单个弱提示或强提示帧不足以证明
/// TUI 已稳定等待输入；只有连续两个强提示帧才允许状态进入 WaitingInput。
/// 其他 CLI 保留既有的逐 chunk 推断行为。
fn stabilize_codex_waiting_status(
    cli_tool: CliTool,
    inferred: SessionStatus,
    strong_waiting: bool,
    strong_streak: &mut u8,
) -> SessionStatus {
    if cli_tool != CliTool::Codex {
        *strong_streak = 0;
        return inferred;
    }

    if inferred != SessionStatus::WaitingInput || !strong_waiting {
        *strong_streak = 0;
        return if inferred == SessionStatus::WaitingInput {
            SessionStatus::Active
        } else {
            inferred
        };
    }

    *strong_streak = strong_streak.saturating_add(1);
    if *strong_streak >= 2 {
        SessionStatus::WaitingInput
    } else {
        SessionStatus::Active
    }
}

fn terminal_tail_lower(clean: &str, max_bytes: usize) -> String {
    let bytes = clean.as_bytes();
    let start = bytes.len().saturating_sub(max_bytes);
    let mut i = start;
    while i < bytes.len() && (bytes[i] & 0b1100_0000) == 0b1000_0000 {
        i += 1;
    }
    clean.get(i..).unwrap_or(clean).to_ascii_lowercase()
}

/// Cursor Agent TUI 等人提示（Workspace Trust / shell 审批 / 输入框）。
fn cursor_agent_waiting_input(tail_lower: &str) -> bool {
    const MARKERS: &[&str] = &[
        "workspace trust",
        "trust this workspace",
        "trust the workspace",
        "run everything",
        "add to allowlist",
        "command approval",
        "needs your approval",
        "waiting for approval",
        "press a to trust",
        "waiting for input",
        "type a message",
        // Codex approval overlays (issue #64-#4): no hook reports these.
        "mcp server to run tool",
        "would you like to run the following command",
        "would you like to make the following edits",
    ];
    MARKERS.iter().any(|m| tail_lower.contains(m))
}

/// Cursor 工具执行中：只认完整短语，不认单独 "running"。
fn cursor_agent_tool_running(tail_lower: &str) -> bool {
    const MARKERS: &[&str] = &[
        "running tool",
        "calling tool",
        "tool call",
        "executing command",
        "running command",
        "shell: ",
        "running shell",
    ];
    MARKERS.iter().any(|m| tail_lower.contains(m))
}

/// Cursor 思考中：避免单字 "thinking" 帧动画；要成短语。
fn cursor_agent_thinking(tail_lower: &str) -> bool {
    const MARKERS: &[&str] = &[
        "thinking…",
        "thinking...",
        "reasoning…",
        "reasoning...",
        "planning next",
        "considering",
    ];
    MARKERS.iter().any(|m| tail_lower.contains(m))
}

/// 获取 Windows Build Number（用于 xterm.js windowsPty 配置）
#[cfg(windows)]
pub fn get_windows_build_number() -> u32 {
    use std::mem::{self, MaybeUninit};
    use windows::Win32::System::SystemInformation::{GetVersionExW, OSVERSIONINFOW};
    unsafe {
        let mut info: OSVERSIONINFOW = MaybeUninit::zeroed().assume_init();
        info.dwOSVersionInfoSize = mem::size_of::<OSVERSIONINFOW>() as u32;
        let _ = GetVersionExW(&mut info);
        info.dwBuildNumber
    }
}

#[cfg(not(windows))]
pub fn get_windows_build_number() -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_replay_suppression_targets_resume_failures_only() {
        use std::time::Duration;
        // 实测：Claude 对话档案从未落盘，`--resume` 报 No conversation found，失败输出被
        // 落盘、下次以 "Session restored" 重放——循环。目标缺失不分时长一律不落盘。
        assert!(should_suppress_cold_replay(
            Some("no conversation found"),
            Duration::from_secs(90)
        ));
        assert!(should_suppress_cold_replay(
            Some("session not found"),
            Duration::from_secs(1)
        ));
        // 宽特征只在很快退出时算失败启动；聊了一阵后退出的画面仍要重放。
        assert!(should_suppress_cold_replay(
            Some("error"),
            Duration::from_secs(3)
        ));
        assert!(!should_suppress_cold_replay(
            Some("error"),
            Duration::from_secs(60)
        ));
        assert!(!should_suppress_cold_replay(None, Duration::from_secs(1)));
    }

    #[test]
    fn suppressed_sessions_are_excluded_from_output_persistence() {
        let (service, _dir) = terminal_service_for_test();
        let buffer = |line: &str| {
            let mut out = OutputBuffer::new(64, 65536);
            out.push(&format!("{line}\r\n"));
            Arc::new(Mutex::new(out))
        };
        {
            let mut dead = service.dead_buffers.lock().unwrap();
            for (id, line) in [("failed", "No conversation found"), ("normal", "hello")] {
                dead.insert(
                    id.to_string(),
                    DeadBufferEntry {
                        output_buffer: buffer(line),
                        replay_buffer: Arc::new(Mutex::new(ReplayBuffer::new(1024))),
                        created_at: Instant::now(),
                        exit_code: Arc::new(Mutex::new(Some(1))),
                        pid: None,
                        last_output_at: 0,
                    },
                );
            }
        }
        service
            .cold_replay_suppressed
            .lock()
            .unwrap()
            .insert("failed".to_string(), Instant::now());

        assert!(service.is_cold_replay_suppressed("failed"));
        assert!(!service.is_cold_replay_suppressed("normal"));
        assert_eq!(service.session_output_ids(), vec!["normal".to_string()]);
        let outputs = service.get_all_session_outputs();
        assert!(outputs.contains_key("normal"));
        assert!(!outputs.contains_key("failed"));
    }

    #[test]
    fn create_session_outcome_reports_the_resolved_provider_with_its_account() {
        use crate::services::provider_resolver::{ModelSource, ProviderSource};

        // 请求没点名供应商、继承到默认供应商：outcome 里要带解析出的那一家，
        // 启动历史 / 会话恢复才能把「供应商 + 账号」成对记下来。
        let managed = ResolvedProviderPlan {
            mode: ProviderMode::Managed,
            selection: LaunchProviderSelection::Inherit,
            source: ProviderSource::DefaultProvider,
            provider: Some(crate::models::provider::Provider {
                id: "provider-a".to_string(),
                ..Default::default()
            }),
            account_id: Some("default".to_string()),
            model_id: None,
            model_label: None,
            model_default_effort: None,
            model_source: ModelSource::NativeDefault,
        };
        let outcome = create_session_outcome("session".to_string(), false, &managed);
        assert_eq!(outcome.resolved_provider_id.as_deref(), Some("provider-a"));
        assert_eq!(outcome.resolved_account_id.as_deref(), Some("default"));

        let native = ResolvedProviderPlan {
            mode: ProviderMode::Native,
            source: ProviderSource::Native,
            provider: None,
            account_id: None,
            ..managed
        };
        let outcome = create_session_outcome("session".to_string(), false, &native);
        assert_eq!(outcome.resolved_provider_id, None);
        assert_eq!(outcome.resolved_account_id, None);
    }
    use crate::models::provider::{Provider, ProviderModel, ProviderType};
    use crate::models::settings::CliLauncherOverride;
    use crate::services::SharedMcpService;

    // ---- 会话数据目录下发（hook 的 DataDirResolver 第一优先级）----
    mod session_data_dir_env {
        use super::super::{apply_session_data_dir_env, SESSION_DATA_DIR_ENV_KEY};
        use crate::utils::PerfEnvRuntime;
        use std::collections::HashMap;
        use std::path::Path;

        fn data_dir() -> &'static Path {
            Path::new(if cfg!(windows) {
                r"C:\Users\me\.cc-panes-dev"
            } else {
                "/home/me/.cc-panes-dev"
            })
        }

        #[test]
        fn local_session_gets_data_dir_without_wslenv() {
            let mut env = HashMap::new();
            apply_session_data_dir_env(&mut env, data_dir(), PerfEnvRuntime::Local);
            assert_eq!(
                env.get(SESSION_DATA_DIR_ENV_KEY).map(String::as_str),
                Some(data_dir().to_string_lossy().as_ref())
            );
            assert!(!env.contains_key("WSLENV"));
        }

        #[test]
        fn wsl_session_gets_data_dir_and_path_translated_wslenv_entry() {
            let mut env = HashMap::new();
            apply_session_data_dir_env(&mut env, data_dir(), PerfEnvRuntime::Wsl);
            assert_eq!(
                env.get(SESSION_DATA_DIR_ENV_KEY).map(String::as_str),
                Some(data_dir().to_string_lossy().as_ref())
            );
            assert_eq!(
                env.get("WSLENV").map(String::as_str),
                Some("CC_PANES_DATA_DIR/p")
            );
        }

        /// 用户进程环境里已有 WSLENV（甚至已有同键不同 flag）时：保留其它条目、同键去重。
        #[test]
        fn wsl_session_merges_into_existing_wslenv_without_duplicates() {
            let mut env = HashMap::from([(
                "WSLENV".to_string(),
                "FOO:CC_PANES_DATA_DIR:BAR/u".to_string(),
            )]);
            apply_session_data_dir_env(&mut env, data_dir(), PerfEnvRuntime::Wsl);
            assert_eq!(
                env.get("WSLENV").map(String::as_str),
                Some("FOO:BAR/u:CC_PANES_DATA_DIR/p")
            );
        }

        #[test]
        fn ssh_session_does_not_get_data_dir() {
            let mut env = HashMap::new();
            apply_session_data_dir_env(&mut env, data_dir(), PerfEnvRuntime::Ssh);
            assert!(!env.contains_key(SESSION_DATA_DIR_ENV_KEY));
            assert!(!env.contains_key("WSLENV"));
        }
    }

    // ---- F5：OSC 9;4 进度徽章旁路通道单元测试 ----
    //
    // 验证 docs/105 F5 三条硬约束：
    //   F5.1 Progress 是独立徽章通道，落盘/清除只动旁路 store，绝不触碰状态机；
    //   F5.2 徽章不覆盖 hook 权威 status（此处只测旁路 store 的纯函数语义，
    //        status 不重叠由 build_session_status_info 的注入点保证）；
    //   F5.3 Running/Indeterminate 停更约 10s TTL 衰减，Paused/Error 黏滞。
    mod osc_progress_badge {
        use super::super::osc_state_detect::{OscSignal, ProgressState};
        use super::*;

        fn store() -> parking_lot::RwLock<HashMap<String, OscProgressEntry>> {
            parking_lot::RwLock::new(HashMap::new())
        }

        fn progress(state: ProgressState, p: u8) -> OscSignal {
            OscSignal::Progress { state, progress: p }
        }

        #[test]
        fn running_signal_lands_in_store() {
            let s = store();
            apply_osc_progress_signal(&s, "sess-1", &progress(ProgressState::Running, 50));
            let badge = resolve_osc_progress(&s, "sess-1", Instant::now());
            assert_eq!(
                badge,
                Some(OscProgressBadge {
                    state: OscProgressState::Running,
                    progress: 50
                })
            );
        }

        #[test]
        fn explicit_clear_removes_entry() {
            let s = store();
            apply_osc_progress_signal(&s, "sess-1", &progress(ProgressState::Running, 50));
            // 9;4;0 → ProgressState::None → 显式清除
            apply_osc_progress_signal(&s, "sess-1", &progress(ProgressState::None, 0));
            assert_eq!(resolve_osc_progress(&s, "sess-1", Instant::now()), None);
            assert!(!s.read().contains_key("sess-1"));
        }

        #[test]
        fn running_decays_after_ttl_and_entry_is_dropped() {
            let s = store();
            // 直接植入一条 20s 前的 Running（超过 10s TTL）
            s.write().insert(
                "sess-1".to_string(),
                OscProgressEntry {
                    badge: OscProgressBadge {
                        state: OscProgressState::Running,
                        progress: 70,
                    },
                    seen_at: Instant::now() - Duration::from_secs(OSC_PROGRESS_TTL_SECS + 10),
                },
            );
            assert_eq!(resolve_osc_progress(&s, "sess-1", Instant::now()), None);
            // 过期条目被 resolve 顺手清掉，避免 map 泄漏
            assert!(!s.read().contains_key("sess-1"));
        }

        #[test]
        fn running_within_ttl_still_resolves() {
            let s = store();
            s.write().insert(
                "sess-1".to_string(),
                OscProgressEntry {
                    badge: OscProgressBadge {
                        state: OscProgressState::Running,
                        progress: 70,
                    },
                    seen_at: Instant::now() - Duration::from_secs(OSC_PROGRESS_TTL_SECS - 3),
                },
            );
            assert_eq!(
                resolve_osc_progress(&s, "sess-1", Instant::now()),
                Some(OscProgressBadge {
                    state: OscProgressState::Running,
                    progress: 70
                })
            );
        }

        #[test]
        fn paused_is_sticky_past_ttl() {
            let s = store();
            s.write().insert(
                "sess-1".to_string(),
                OscProgressEntry {
                    badge: OscProgressBadge {
                        state: OscProgressState::Paused,
                        progress: 30,
                    },
                    seen_at: Instant::now() - Duration::from_secs(OSC_PROGRESS_TTL_SECS + 999),
                },
            );
            // Paused/Error 黏滞：ConEmu 协议要求显式 9;4;0 清除，不做 TTL 衰减
            assert_eq!(
                resolve_osc_progress(&s, "sess-1", Instant::now()),
                Some(OscProgressBadge {
                    state: OscProgressState::Paused,
                    progress: 30
                })
            );
        }

        #[test]
        fn error_is_sticky_past_ttl() {
            let s = store();
            s.write().insert(
                "sess-1".to_string(),
                OscProgressEntry {
                    badge: OscProgressBadge {
                        state: OscProgressState::Error,
                        progress: 10,
                    },
                    seen_at: Instant::now() - Duration::from_secs(OSC_PROGRESS_TTL_SECS + 999),
                },
            );
            assert_eq!(
                resolve_osc_progress(&s, "sess-1", Instant::now()),
                Some(OscProgressBadge {
                    state: OscProgressState::Error,
                    progress: 10
                })
            );
        }

        #[test]
        fn badge_mapping_covers_all_states_and_clears_on_none() {
            assert_eq!(osc_badge_from_signal(ProgressState::None, 0), None);
            assert_eq!(
                osc_badge_from_signal(ProgressState::Running, 42),
                Some(OscProgressBadge {
                    state: OscProgressState::Running,
                    progress: 42
                })
            );
            assert_eq!(
                osc_badge_from_signal(ProgressState::Paused, 7),
                Some(OscProgressBadge {
                    state: OscProgressState::Paused,
                    progress: 7
                })
            );
            assert_eq!(
                osc_badge_from_signal(ProgressState::Error, 9),
                Some(OscProgressBadge {
                    state: OscProgressState::Error,
                    progress: 9
                })
            );
            assert_eq!(
                osc_badge_from_signal(ProgressState::Indeterminate, 0),
                Some(OscProgressBadge {
                    state: OscProgressState::Indeterminate,
                    progress: 0
                })
            );
        }

        #[test]
        fn non_progress_signals_are_ignored() {
            let s = store();
            // F5.1：Progress 以外的 OSC 信号绝不动旁路 store（更不进状态机）
            apply_osc_progress_signal(
                &s,
                "sess-1",
                &OscSignal::Event {
                    name: "turn-end".to_string(),
                },
            );
            apply_osc_progress_signal(
                &s,
                "sess-1",
                &OscSignal::CommandExited { exit_code: Some(0) },
            );
            assert!(s.read().is_empty());
        }

        #[test]
        fn sessions_are_isolated_in_store() {
            let s = store();
            apply_osc_progress_signal(&s, "a", &progress(ProgressState::Running, 10));
            apply_osc_progress_signal(&s, "b", &progress(ProgressState::Paused, 20));
            assert_eq!(
                resolve_osc_progress(&s, "a", Instant::now()).map(|b| b.state),
                Some(OscProgressState::Running)
            );
            assert_eq!(
                resolve_osc_progress(&s, "b", Instant::now()).map(|b| b.state),
                Some(OscProgressState::Paused)
            );
        }
    }

    #[test]
    fn issue64_output_reads_persisted_history_after_memory_is_gone() {
        let (service, _temp_dir) = terminal_service_for_test();
        crate::services::write_session_output(
            &service.app_paths,
            "persisted",
            &["first".into(), "last".into()],
        )
        .unwrap();
        assert_eq!(
            service.get_session_output("persisted", 1).unwrap().lines,
            ["last"]
        );
        assert!(service.get_session_output("../outside", 0).is_err());
    }

    #[test]
    fn issue64_redraw_replaces_cells_instead_of_concatenating_frames() {
        let mut buffer = OutputBuffer::new(64, 65536);
        buffer.push("question\r\n✢ Seasoning…39");
        buffer.push("\r\x1b[2K· Seasoning…664");
        buffer.push("\r\x1b[2Kfinal answer\r\n");
        assert_eq!(buffer.get_recent(0), ["question", "final answer"]);
    }

    #[test]
    fn issue64_cursor_up_redraw_collapses_frames_across_chunks() {
        let mut buffer = OutputBuffer::new(64, 65536);
        buffer.push("prompt\r\nold status\r\nold footer");
        buffer.push("\x1b[");
        buffer.push("1A\r\x1b[Jfinal answer");
        assert_eq!(buffer.get_recent(0), ["prompt", "final answer"]);
    }

    #[test]
    fn issue64_structured_waiting_survives_stale_hook_and_spinner_output() {
        let status = Mutex::new(SessionStatus::WaitingInput);
        let last_hook = Mutex::new(Some(Instant::now() - Duration::from_secs(85 * 60)));
        let (actual, hook_active) = update_pty_status(
            &status,
            &last_hook,
            false,
            SessionStatus::Active,
            Instant::now(),
        );
        assert_eq!(actual, SessionStatus::WaitingInput);
        assert!(hook_active);
    }

    /// PTY 是字节流，转义序列会被切在任意位置。`strip_ansi_escapes` 对未终止的序列是
    /// **整段吞掉**（连 ESC 一起），所以前半不可恢复、后半丢了前缀就当正文留下——
    /// 实测残渣形如 `8;248;242m`。必须在剥离**之前**把尾巴切出来 carry 到下个 chunk。
    #[test]
    fn carries_an_escape_sequence_split_across_chunks() {
        let mut buffer = OutputBuffer::new(64, 65536);

        // 同一个 \x1b[38;2;248;248;242m 被切成两半分别到达。
        buffer.push("hello\u{1b}[38;2;24");
        buffer.push("8;248;242mworld\n");

        let output = buffer.get_recent(0).join("\n");
        assert_eq!(output.trim_end(), "helloworld");
        assert!(
            !output.contains("8;248;242m"),
            "转义序列的后半被当成正文留下了：{output:?}"
        );
    }

    #[test]
    fn does_not_hold_output_hostage_for_a_stray_escape() {
        let mut buffer = OutputBuffer::new(64, 65536);

        // 孤立 ESC 后面跟着大量正文：攒满上限就该放行，不能无限扣着不吐。
        buffer.push("\u{1b}");
        buffer.push(&"x".repeat(256));
        buffer.push("\n");

        assert!(buffer.get_recent(0).join("\n").contains(&"x".repeat(64)));
    }

    /// OSC 可以很长：OSC 8 超链接带一条百余字符的 URL 就逼近旧的 128 上限，
    /// OSC 52 往剪贴板塞 1KB 更是 1300+ 字节。超限会退回「前半被吞、后半裸奔」，
    /// 所以字符串型转义必须单独给一档。
    #[test]
    fn carries_long_osc_sequences_that_would_bust_the_csi_limit() {
        let url = "x".repeat(600);
        let head = format!("\u{1b}]8;;https://example.com/{url}");
        let mut buffer = OutputBuffer::new(64, 1 << 20);
        buffer.push(&format!("before{head}"));
        buffer.push("\u{7}link\n");

        let output = buffer.get_recent(0).join("\n");
        assert!(output.contains("beforelink"), "{output:?}");
        assert!(
            !output.contains("example.com"),
            "OSC 载荷漏成正文：{output:?}"
        );
    }

    /// 前端会代答终端查询（CPR / DA / OSC 颜色）。回显开着时把回复写下去，它会变成
    /// 屏幕上的可见垃圾（`^[[1;1R` 这类），**并且**进入 slave 的输入队列污染下一个读
    /// stdin 的程序——Orca 那边的症状是 `gh auth login` 直接报 escape-sequence error 死掉。
    #[test]
    fn suppresses_a_query_reply_while_the_tty_echoes() {
        let (service, _temp_dir) = terminal_service_for_test();
        let writes = Arc::new(Mutex::new(Vec::new()));
        install_recording_session_with_echo(
            &service,
            "echo-on",
            writes.clone(),
            None,
            None,
            Some(true),
        );

        service
            .write_reply("echo-on", "\u{1b}[1;1R")
            .expect("write_reply");

        assert!(
            writes.lock().expect("writes").is_empty(),
            "回显开着时代答回复必须被抑制"
        );
    }

    /// ECHO 开而 ICANON 关时程序**读得到**回复（实测 slave 侧拿到完整 `\x1b[1;1R`），
    /// 那里抑制就是把它正等着的东西吞掉 —— 制造永久阻塞，比一串可见垃圾严重得多。
    /// 判据因此是 ECHO && ICANON，由 `cooked_echo_enabled` 一并判定。
    #[test]
    fn still_writes_query_replies_when_echo_is_off_or_unknown() {
        for (label, echo) in [("echo-off", Some(false)), ("echo-unknown", None)] {
            let (service, _temp_dir) = terminal_service_for_test();
            let writes = Arc::new(Mutex::new(Vec::new()));
            install_recording_session_with_echo(&service, label, writes.clone(), None, None, echo);

            service
                .write_reply(label, "\u{1b}[1;1R")
                .expect("write_reply");

            // 判不出来就照写：拿"不知道"当"是"会把子进程等着的 CPR 吞掉、令其永久阻塞。
            assert!(
                !writes.lock().expect("writes").is_empty(),
                "{label}: 回复不该被抑制"
            );
        }
    }

    /// 用户按键**不受**回显判定影响——cooked 提示符下打字本来就该被回显。
    #[test]
    fn user_input_is_never_suppressed_by_echo() {
        let (service, _temp_dir) = terminal_service_for_test();
        let writes = Arc::new(Mutex::new(Vec::new()));
        install_recording_session_with_echo(
            &service,
            "typing",
            writes.clone(),
            None,
            None,
            Some(true),
        );

        service.write("typing", "ls\r").expect("write");

        assert!(!writes.lock().expect("writes").is_empty());
    }

    /// `paste_ready` 只代表「观察到了 DECSET 2004」。Windows ConPTY 从不转发它，
    /// TUI 启动早期也来不及宣告——而 dispatch_task 注入 prompt 正是最常见路径。
    /// 那时把多行文本原样写下去，第一个换行就会把 composer 里停着的用户草稿提交出去。
    #[test]
    fn wraps_multiline_submit_for_a_tui_even_without_observed_paste_ready() {
        let (service, _temp_dir) = terminal_service_for_test();
        let writes = Arc::new(Mutex::new(Vec::new()));
        install_recording_session_full(
            &service,
            "agent",
            writes.clone(),
            None,
            None,
            None,
            CliTool::Claude,
        );

        service
            .submit_text_to_session("agent", "first line\nsecond line")
            .expect("submit");

        let joined = writes.lock().expect("writes").join("");
        assert!(joined.contains("\u{1b}[200~"), "未包括号粘贴：{joined:?}");
        assert!(joined.contains("\u{1b}[201~"), "缺结束标记：{joined:?}");
    }

    /// 纯 shell 期待的恰恰相反：多行就是多条命令，逐行执行才对。包上括号粘贴
    /// 只会让它把 `[200~` 当字面输入。
    #[test]
    fn leaves_multiline_submit_raw_for_a_plain_shell() {
        let (service, _temp_dir) = terminal_service_for_test();
        let writes = Arc::new(Mutex::new(Vec::new()));
        install_recording_session_full(
            &service,
            "shell",
            writes.clone(),
            None,
            None,
            None,
            CliTool::None,
        );

        service
            .submit_text_to_session("shell", "echo a\necho b")
            .expect("submit");

        let joined = writes.lock().expect("writes").join("");
        assert!(
            !joined.contains("\u{1b}[200~"),
            "纯 shell 不该被包裹：{joined:?}"
        );
    }

    /// 单行没有这个问题——没有内嵌换行就不会提前提交，保持原行为避免多余标记。
    #[test]
    fn leaves_single_line_submit_raw_without_paste_ready() {
        let (service, _temp_dir) = terminal_service_for_test();
        let writes = Arc::new(Mutex::new(Vec::new()));
        install_recording_session_full(
            &service,
            "agent",
            writes.clone(),
            None,
            None,
            None,
            CliTool::Claude,
        );

        service
            .submit_text_to_session("agent", "just one line")
            .expect("submit");

        let joined = writes.lock().expect("writes").join("");
        assert!(
            !joined.contains("\u{1b}[200~"),
            "单行不该被包裹：{joined:?}"
        );
    }

    /// waitFor 参数的 schema 是 `Vec<String>`，客户端只能猜大小写——实测两个
    /// 不同的 agent 第一次都发了 `"Idle"`。alias 让两种写法都过；序列化端
    /// 必须保持 camelCase 不变（前端与 hook 通道都按它匹配）。
    #[test]
    fn session_status_accepts_both_cases_but_serializes_camel() {
        for (input, expected) in [
            ("\"idle\"", SessionStatus::Idle),
            ("\"Idle\"", SessionStatus::Idle),
            ("\"waitingInput\"", SessionStatus::WaitingInput),
            ("\"WaitingInput\"", SessionStatus::WaitingInput),
            ("\"toolRunning\"", SessionStatus::ToolRunning),
            ("\"ToolRunning\"", SessionStatus::ToolRunning),
            ("\"active\"", SessionStatus::Active),
            ("\"Active\"", SessionStatus::Active),
        ] {
            let parsed: SessionStatus = serde_json::from_str(input).unwrap();
            assert_eq!(parsed, expected, "input {input}");
        }
        assert_eq!(
            serde_json::to_string(&SessionStatus::WaitingInput).unwrap(),
            "\"waitingInput\""
        );
        assert_eq!(
            serde_json::to_string(&SessionStatus::Active).unwrap(),
            "\"active\""
        );
    }
    use crate::models::shared_mcp::{BridgeMode, SharedMcpServerConfig};
    use crate::services::{ProjectCliHooksService, ProviderService, SettingsService};
    use crate::utils::orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE;
    use crate::utils::AppPaths;
    use std::io;

    #[test]
    fn create_session_outcome_exposes_provider_default_model() {
        let provider = Provider {
            id: "anthropic-proxy".to_string(),
            name: "Anthropic Proxy".to_string(),
            provider_type: ProviderType::Anthropic,
            api_key: Some("test-secret".to_string()),
            base_url: Some("https://example.test".to_string()),
            region: None,
            project_id: None,
            aws_profile: None,
            config_dir: None,
            models: vec![ProviderModel {
                id: "provider-default".to_string(),
                label: None,
                default_effort: None,
                context_window_tokens: Some(200_000),
                context_size: None,
                hidden: false,
            }],
            default_model_id: Some("provider-default".to_string()),
            codex_wire_api: None,
            is_default: true,
            ..Provider::default()
        };
        let provider_plan = resolve_provider_plan(
            ProviderResolutionInput {
                cli_tool: CliTool::Claude,
                selection: LaunchProviderSelection::Inherit,
                requested_provider_id: None,
                requested_model_id: None,
                profile_provider_id: None,
                profile_model_id: None,
                workspace_provider_id: None,
                requested_account_id: None,
                profile_account_id: None,
                workspace_account_id: None,
                default_provider_id: Some("anthropic-proxy"),
                adapter_options: None,
            },
            &[ProviderService::normalize_legacy_provider(provider).expect("normalize provider")],
            &CliToolRegistry::with_builtin_adapters(),
        )
        .expect("resolve provider default model");

        let outcome = create_session_outcome("session-1".to_string(), false, &provider_plan);

        assert_eq!(
            outcome.resolved_model_id.as_deref(),
            Some("provider-default")
        );
    }

    pub(super) fn pi_rpc_test_service() -> (Arc<TerminalService>, tempfile::TempDir) {
        pi_rpc_test_service_with_secrets(None)
    }

    /// `secrets` 为 `None` = 没有钥匙串（密钥留在文件里）；给一个内存存储 = 钥匙串可用。
    fn pi_rpc_test_service_with_secrets(
        secrets: Option<Arc<crate::services::ProviderSecretStore>>,
    ) -> (Arc<TerminalService>, tempfile::TempDir) {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let app_paths = Arc::new(AppPaths::new(Some(
            temp_dir.path().to_string_lossy().to_string(),
        )));
        let settings_service = Arc::new(SettingsService::new_with_config_path(
            temp_dir.path().join("config.toml"),
        ));
        let mut settings = settings_service.get_settings();
        settings.cli_launchers.overrides.insert(
            "pi".to_string(),
            CliLauncherOverride {
                command: "pi-test".to_string(),
            },
        );
        settings_service
            .update_settings(settings)
            .expect("configure Pi test launcher");
        let registry = Arc::new(CliToolRegistry::with_builtin_adapters());
        let provider_service = match secrets {
            Some(store) => ProviderService::with_secret_store(app_paths.providers_path(), store),
            None => ProviderService::new(app_paths.providers_path()),
        };
        let service = Arc::new(TerminalService::new(
            settings_service,
            Arc::new(provider_service),
            app_paths,
            registry.clone(),
            Arc::new(ProjectCliHooksService::new(registry)),
            Arc::new(SshCredentialService::new_memory()),
        ));
        (service, temp_dir)
    }

    fn two_account_openai_provider() -> Provider {
        use crate::models::provider::{AccountKind, ProviderAccount, ProviderEnvVar};
        let account = |id: &str, secret: &str| ProviderAccount {
            id: id.to_string(),
            name: id.to_string(),
            kind: AccountKind::ApiKey,
            secret: Some(secret.to_string()),
            ..ProviderAccount::default()
        };
        Provider {
            id: "openai-pi".to_string(),
            name: "OpenAI for Pi".to_string(),
            provider_type: ProviderType::OpenAI,
            models: vec![ProviderModel {
                id: "gpt-5-test".to_string(),
                label: None,
                default_effort: None,
                context_window_tokens: None,
                context_size: None,
                hidden: false,
            }],
            default_model_id: Some("gpt-5-test".to_string()),
            accounts: vec![
                account("work", "sk-work-key"),
                account("home", "sk-home-key"),
            ],
            default_account_id: Some("home".to_string()),
            env: vec![ProviderEnvVar {
                name: "MY_CUSTOM_FLAG".to_string(),
                value: Some("on".to_string()),
                ..ProviderEnvVar::default()
            }],
            ..Provider::default()
        }
    }

    fn managed_pi_request(project_path: &std::path::Path) -> CreateSessionRequest {
        let mut request = pi_rpc_request(project_path);
        request.provider_selection = LaunchProviderSelection::Explicit;
        request.provider_id = Some("openai-pi".to_string());
        request.model_id = None;
        request.adapter_options = Some(HashMap::from([(
            "piTransport".to_string(),
            serde_json::json!("rpc"),
        )]));
        request
    }

    #[test]
    fn launch_uses_the_requested_account_and_the_default_account_otherwise() {
        let (service, temp_dir) = pi_rpc_test_service();
        service
            .provider_service
            .add_provider(two_account_openai_provider())
            .expect("add provider with two accounts");
        let mut request = managed_pi_request(temp_dir.path());

        // 不指定账号：默认账号。
        let spec = service
            .build_pi_rpc_launch_spec(&request)
            .expect("launch with the default account");
        assert_eq!(
            spec.env.get("OPENAI_API_KEY").map(String::as_str),
            Some("sk-home-key")
        );
        // 用户填的环境变量确实带进了这次启动。
        assert_eq!(
            spec.env.get("MY_CUSTOM_FLAG").map(String::as_str),
            Some("on")
        );

        // 指定账号：各用各的密钥。
        request.provider_account_id = Some("work".to_string());
        let spec = service
            .build_pi_rpc_launch_spec(&request)
            .expect("launch with the requested account");
        assert_eq!(
            spec.env.get("OPENAI_API_KEY").map(String::as_str),
            Some("sk-work-key")
        );
        assert!(!spec.env.values().any(|value| value == "sk-home-key"));

        // 指定了不存在的账号：明确报错。
        request.provider_account_id = Some("gone".to_string());
        let error = service.build_pi_rpc_launch_spec(&request).unwrap_err();
        assert_eq!(error.code(), Some("PROVIDER_ACCOUNT_NOT_FOUND"));
    }

    /// 登录账号的目录是本机路径：WSL / SSH 会话直接拒绝并给出明确的错误，
    /// 不会把 `CODEX_HOME=<本机路径>` 带到那一侧。拒绝发生在创建 PTY 之前。
    #[test]
    fn login_account_launch_is_rejected_for_wsl_and_ssh_sessions() {
        use crate::models::provider::{AccountKind, ProviderAccount};
        use crate::services::TerminalBackend;

        let (service, temp_dir) = pi_rpc_test_service();
        let account_dir = temp_dir.path().join("login-accounts").join("codex-abc");
        std::fs::create_dir_all(&account_dir).expect("account dir");
        let mut provider = two_account_openai_provider();
        provider.accounts.push(ProviderAccount {
            id: "codex-abc".to_string(),
            name: "第二个号".to_string(),
            kind: AccountKind::Login,
            cli_tool: Some("codex".to_string()),
            config_dir: Some(account_dir.to_string_lossy().into_owned()),
            ..ProviderAccount::default()
        });
        service
            .provider_service
            .add_provider(provider)
            .expect("add provider with a login account");

        let mut request = pi_rpc_request(temp_dir.path());
        request.cli_tool = CliTool::Codex;
        request.adapter_options = None;
        request.provider_selection = LaunchProviderSelection::Explicit;
        request.provider_id = Some("openai-pi".to_string());
        request.provider_account_id = Some("codex-abc".to_string());

        let mut wsl_request = request.clone();
        wsl_request.wsl = Some(crate::models::WslLaunchInfo {
            remote_path: "/home/u/project".to_string(),
            workspace_remote_path: None,
            distro: Some("Ubuntu".to_string()),
        });
        let error = TerminalBackend::create_session(service.as_ref(), wsl_request).unwrap_err();
        // WSL 只在 Windows 上存在；别的平台在更早的地方就拒绝了 WSL 本身
        // （登录账号 + WSL 的规则本身由 provider_resolver 的测试在所有平台上覆盖）。
        let expected = if cfg!(windows) {
            "PROVIDER_LOGIN_ACCOUNT_LOCAL_ONLY"
        } else {
            "WSL_UNSUPPORTED"
        };
        assert_eq!(error.code(), Some(expected));
        assert!(!error.to_string().contains(&*account_dir.to_string_lossy()));

        let mut ssh_request = request;
        ssh_request.ssh = Some(
            serde_json::from_value(serde_json::json!({
                "host": "example.test",
                "port": 22,
                "remotePath": "/srv/project"
            }))
            .expect("ssh connection info"),
        );
        let error = TerminalBackend::create_session(service.as_ref(), ssh_request).unwrap_err();
        assert_eq!(error.code(), Some("PROVIDER_LOGIN_ACCOUNT_LOCAL_ONLY"));
        assert!(service.session_output_ids().is_empty());
    }

    #[test]
    fn launch_secret_entries_cover_exactly_the_account_this_launch_uses() {
        let secrets = Arc::new(crate::services::ProviderSecretStore::memory());
        let (service, temp_dir) = pi_rpc_test_service_with_secrets(Some(secrets));
        service
            .provider_service
            .add_provider(two_account_openai_provider())
            .expect("add provider with two accounts");
        let mut request = managed_pi_request(temp_dir.path());

        // 主程序在把请求发给 daemon 前调用：只读出这次启动要用的那一条。
        let entries = service
            .launch_provider_secret_entries(&request)
            .expect("resolve launch secrets")
            .expect("managed launch");
        assert_eq!(
            entries,
            HashMap::from([(
                crate::services::account_secret_key("openai-pi", "home"),
                "sk-home-key".to_string()
            )])
        );

        request.provider_account_id = Some("work".to_string());
        let entries = service
            .launch_provider_secret_entries(&request)
            .expect("resolve launch secrets")
            .expect("managed launch");
        assert_eq!(
            entries.get(&crate::services::account_secret_key("openai-pi", "work")),
            Some(&"sk-work-key".to_string())
        );
        assert_eq!(entries.len(), 1);

        // 原生启动没有要推的东西。
        request.provider_selection = LaunchProviderSelection::None;
        assert!(service
            .launch_provider_secret_entries(&request)
            .expect("resolve launch secrets")
            .is_none());
    }

    pub(super) fn pi_rpc_request(project_path: &std::path::Path) -> CreateSessionRequest {
        CreateSessionRequest {
            launch_id: Some("launch-pi-rpc".to_string()),
            launch_cwd: None,
            project_path: project_path.to_string_lossy().to_string(),
            cols: 120,
            rows: 32,
            workspace_name: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::None,
            launch_profile_id: None,
            workspace_path: None,
            workspace_snapshot_id: None,
            origin_layout_id: None,
            origin_tab_id: None,
            origin_terminal_pane_id: None,
            expected_saved_session_id: None,
            launch_claude: false,
            cli_tool: CliTool::Pi,
            resume_id: None,
            skip_mcp: false,
            append_system_prompt: Some("Use the project conventions.".to_string()),
            initial_prompt: Some("Do not put this in argv.".to_string()),
            yolo_mode: Some(true),
            adapter_options: Some(HashMap::from([
                ("piTransport".to_string(), serde_json::json!("rpc")),
                (
                    "piNativeProvider".to_string(),
                    serde_json::json!("anthropic"),
                ),
                (
                    "piNativeModel".to_string(),
                    serde_json::json!("claude-sonnet"),
                ),
                ("piProjectTrust".to_string(), serde_json::json!("approve")),
                ("piSessionName".to_string(), serde_json::json!("RPC test")),
            ])),
            extra_env: None,
            ssh: None,
            wsl: None,
        }
    }

    #[test]
    fn pi_rpc_launch_spec_uses_adapter_resolution_without_prompt_in_argv() {
        let (service, temp_dir) = pi_rpc_test_service();
        let request = pi_rpc_request(temp_dir.path());

        let spec = service
            .build_pi_rpc_launch_spec(&request)
            .expect("build local Pi RPC launch spec");

        assert_eq!(spec.command, "pi-test");
        assert_eq!(spec.cwd, temp_dir.path().to_string_lossy());
        assert_eq!(
            spec.args,
            vec![
                "--mode",
                "rpc",
                "--provider",
                "anthropic",
                "--model",
                "claude-sonnet",
                "--append-system-prompt",
                "Use the project conventions.",
                "--name",
                "RPC test",
                "--approve",
            ]
        );
        assert!(!spec
            .args
            .iter()
            .any(|arg| arg.contains("Do not put this in argv.")));
        assert_eq!(
            spec.env.get("CC_PANES_LAUNCH_ID").map(String::as_str),
            Some("launch-pi-rpc")
        );
        assert!(!spec.args.iter().any(|arg| arg == "--api-key"));
        assert!(spec.managed_state_cleanup.is_none());
    }

    #[test]
    fn pi_rpc_launch_spec_injects_managed_credentials_only_into_environment() {
        let (service, temp_dir) = pi_rpc_test_service();
        service
            .provider_service
            .add_provider(Provider {
                id: "openai-pi".to_string(),
                name: "OpenAI for Pi".to_string(),
                provider_type: ProviderType::OpenAI,
                api_key: Some("test-managed-secret".to_string()),
                base_url: None,
                region: None,
                project_id: None,
                aws_profile: None,
                config_dir: None,
                models: vec![ProviderModel {
                    id: "gpt-5-test".to_string(),
                    label: None,
                    default_effort: None,
                    context_window_tokens: None,
                    context_size: None,
                    hidden: false,
                }],
                default_model_id: Some("gpt-5-test".to_string()),
                codex_wire_api: None,
                is_default: false,
                ..Provider::default()
            })
            .expect("add managed provider");
        let mut request = pi_rpc_request(temp_dir.path());
        request.provider_selection = LaunchProviderSelection::Explicit;
        request.provider_id = Some("openai-pi".to_string());
        request.model_id = None;
        request.adapter_options = Some(HashMap::from([(
            "piTransport".to_string(),
            serde_json::json!("rpc"),
        )]));
        request.extra_env = Some(HashMap::from([
            ("CODEX_API_KEY".to_string(), "wrong-extra-key".to_string()),
            (
                "OPENAI_BASE_URL".to_string(),
                "https://wrong-extra-endpoint.example/v1".to_string(),
            ),
            ("OPENAI_API_KEY".to_string(), "wrong-extra-key".to_string()),
        ]));

        let spec = service
            .build_pi_rpc_launch_spec(&request)
            .expect("build managed Pi RPC launch spec");

        assert!(spec
            .args
            .windows(2)
            .any(|pair| pair == ["--provider", "openai"]));
        assert!(spec
            .args
            .windows(2)
            .any(|pair| pair == ["--model", "gpt-5-test"]));
        assert_eq!(
            spec.env.get("OPENAI_API_KEY").map(String::as_str),
            Some("test-managed-secret")
        );
        assert!(!spec.env.contains_key("CODEX_API_KEY"));
        assert!(!spec.env.contains_key("OPENAI_BASE_URL"));
        assert!(spec.env_remove.iter().any(|key| key == "OPENAI_API_KEY"));
        assert!(!spec
            .args
            .iter()
            .any(|arg| arg.contains("test-managed-secret")));
        assert!(spec.managed_state_cleanup.is_some());
    }

    #[test]
    fn pi_rpc_launch_publishes_explicit_skills_to_the_managed_agent_root() {
        let (service, temp_dir) = pi_rpc_test_service();
        let templates_dir = temp_dir
            .path()
            .join("resource")
            .join("resources")
            .join("claude-bundle")
            .join("default-skills");
        std::fs::create_dir_all(&templates_dir).expect("create Pi skill templates");
        std::fs::write(
            templates_dir.join("manifest.json"),
            r#"{
                "schemaVersion": 2,
                "namespace": "ccpanes",
                "skills": [{
                    "name": "pi-check",
                    "file": "pi-check.md",
                    "delivery": {
                        "portable": true,
                        "modes": ["piSkill"],
                        "requiresCcpanesMcp": false
                    }
                }]
            }"#,
        )
        .expect("write Pi skill manifest");
        std::fs::write(
            templates_dir.join("pi-check.md"),
            "---\nname: ccpanes-pi-check\ndescription: Verify managed Pi Skill publication.\n---\n# Pi check\n",
        )
        .expect("write Pi skill template");
        service.set_sidecar_resource_dir(temp_dir.path().join("resource"));
        service
            .provider_service
            .add_provider(Provider {
                id: "openai-pi".to_string(),
                name: "OpenAI for Pi".to_string(),
                provider_type: ProviderType::OpenAI,
                api_key: Some("test-managed-secret".to_string()),
                base_url: None,
                region: None,
                project_id: None,
                aws_profile: None,
                config_dir: None,
                models: vec![ProviderModel {
                    id: "gpt-5-test".to_string(),
                    label: None,
                    default_effort: None,
                    context_window_tokens: None,
                    context_size: None,
                    hidden: false,
                }],
                default_model_id: Some("gpt-5-test".to_string()),
                codex_wire_api: None,
                is_default: false,
                ..Provider::default()
            })
            .expect("add managed provider");
        let mut request = pi_rpc_request(temp_dir.path());
        request.provider_selection = LaunchProviderSelection::Explicit;
        request.provider_id = Some("openai-pi".to_string());
        request.adapter_options = Some(HashMap::from([(
            "piTransport".to_string(),
            serde_json::json!("rpc"),
        )]));

        let spec = service
            .build_pi_rpc_launch_spec(&request)
            .expect("build managed Pi RPC launch spec");
        let agent_root = spec
            .env
            .get(cc_cli_adapters::PI_CODING_AGENT_DIR_ENV)
            .expect("managed Pi agent root");

        assert_eq!(
            std::path::PathBuf::from(agent_root),
            cc_cli_adapters::pi_managed_state_dir(temp_dir.path(), "launch-pi-rpc")
        );
        assert!(std::path::Path::new(agent_root)
            .join("skills")
            .join("ccpanes-pi-check")
            .join("SKILL.md")
            .is_file());
    }

    #[test]
    fn pi_rpc_rejects_non_local_and_pty_transports() {
        let (service, temp_dir) = pi_rpc_test_service();
        let mut wsl_request = pi_rpc_request(temp_dir.path());
        wsl_request.wsl = Some(WslLaunchInfo {
            remote_path: "/workspace/pi".to_string(),
            workspace_remote_path: None,
            distro: Some("Ubuntu".to_string()),
        });
        let error = service
            .build_pi_rpc_launch_spec(&wsl_request)
            .expect_err("WSL RPC must be rejected explicitly");
        assert_eq!(error.code(), Some("PI_RPC_LOCAL_ONLY"));

        let mut pty_request = pi_rpc_request(temp_dir.path());
        pty_request.adapter_options = Some(HashMap::from([(
            "piTransport".to_string(),
            serde_json::json!("rpc"),
        )]));
        let error =
            match <TerminalService as crate::services::TerminalBackend>::create_session_with_outcome(
                service.as_ref(),
                pty_request,
            ) {
                Ok(_) => panic!("Pi RPC transport must not start a PTY session"),
                Err(error) => error,
            };
        assert_eq!(error.code(), Some("PI_RPC_PTY_UNSUPPORTED"));
    }

    fn minimal_profile() -> LaunchProfile {
        serde_json::from_value(serde_json::json!({
            "id": "p1",
            "name": "p1",
            "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-01T00:00:00Z"
        }))
        .unwrap()
    }

    #[test]
    fn skill_mount_paths_include_workspace_root_unless_profile_opts_out() {
        let temp = tempfile::tempdir().unwrap();
        let builtin = temp.path().join("builtin");
        let workspace = temp.path().join("ws-skills");
        std::fs::create_dir_all(&builtin).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();

        let paths = skill_mount_paths_for_profile(None, &builtin, Some(&workspace));
        assert_eq!(paths.len(), 2);
        assert!(paths[1].ends_with("ws-skills"));

        let mut profile = minimal_profile();
        profile.skill_policy.include_workspace_skills = false;
        let paths = skill_mount_paths_for_profile(Some(&profile), &builtin, Some(&workspace));
        assert_eq!(paths.len(), 1);

        profile.skill_policy.mode = LaunchProfileSkillMode::Disabled;
        assert!(
            skill_mount_paths_for_profile(Some(&profile), &builtin, Some(&workspace)).is_empty()
        );

        // 目录不存在不挂
        let missing = temp.path().join("nope");
        assert_eq!(
            skill_mount_paths_for_profile(None, &builtin, Some(&missing)).len(),
            1
        );
    }

    #[test]
    fn skill_mount_paths_mount_builtin_subset_per_profile_selection() {
        let temp = tempfile::tempdir().unwrap();
        let builtin = temp.path().join("skills").join("builtin");
        std::fs::create_dir_all(builtin.join(".claude-plugin")).unwrap();
        std::fs::write(builtin.join(".claude-plugin/plugin.json"), "{}").unwrap();
        for name in ["ccpanes-launch-task", "ccpanes-admin"] {
            let dir = builtin.join("skills").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("SKILL.md"), name).unwrap();
        }
        let builtin_str = builtin.to_string_lossy().into_owned();

        // core 模式、没有关掉任何内置技能 → 原目录
        let mut profile = minimal_profile();
        assert_eq!(
            skill_mount_paths_for_profile(Some(&profile), &builtin, None),
            vec![builtin_str.clone()]
        );

        // core 模式关掉一个 → 子集目录，只含剩下的技能
        profile.skill_policy.disabled_skill_ids = vec!["builtin:ccpanes-admin".into()];
        let paths = skill_mount_paths_for_profile(Some(&profile), &builtin, None);
        assert_eq!(paths.len(), 1);
        let subset = std::path::PathBuf::from(&paths[0]);
        assert!(subset.starts_with(temp.path().join("skills").join("builtin-sets")));
        assert!(subset.join("skills/ccpanes-launch-task/SKILL.md").is_file());
        assert!(!subset.join("skills/ccpanes-admin").exists());
        assert!(subset.join(".claude-plugin/plugin.json").is_file());

        // custom 模式一个内置技能都没选 → 不挂内置目录
        profile.skill_policy.mode = LaunchProfileSkillMode::Custom;
        profile.skill_policy.enabled_skill_ids = vec!["user:mine".into()];
        assert!(skill_mount_paths_for_profile(Some(&profile), &builtin, None).is_empty());

        // custom 模式选全了 → 原目录
        profile.skill_policy.enabled_skill_ids = vec![
            "builtin:ccpanes-launch-task".into(),
            "builtin:ccpanes-admin".into(),
        ];
        assert_eq!(
            skill_mount_paths_for_profile(Some(&profile), &builtin, None),
            vec![builtin_str]
        );
    }

    #[test]
    fn workspace_skill_prompt_inlines_skills_and_respects_policy() {
        let skill = crate::services::ProjectSkillContent {
            skill: crate::services::ProjectSkill {
                id: "workspace::review".into(),
                name: "review".into(),
                description: Some("Review PRs".into()),
                root: "workspace".into(),
                rel_dir: "review".into(),
                dir_path: "D:/data/workspaces/alpha/skills/skills/review".into(),
                skill_md_path: String::new(),
                file_count: 1,
                has_scripts: false,
                consumers: vec![],
            },
            content: "---\nname: review\n---\nBe strict.".into(),
            files: vec!["SKILL.md".into()],
        };
        let prompt = workspace_skill_session_prompt(None, std::slice::from_ref(&skill)).unwrap();
        assert!(prompt.starts_with("<ccpanes-workspace-skills>"));
        assert!(prompt.contains("## review"));
        assert!(prompt.contains("Review PRs"));
        assert!(prompt.contains("Skill directory: D:/data/workspaces/alpha/skills/skills/review"));
        assert!(prompt.contains("Be strict."));

        assert!(workspace_skill_session_prompt(None, &[]).is_none());
        let mut profile = minimal_profile();
        profile.skill_policy.include_workspace_skills = false;
        assert!(
            workspace_skill_session_prompt(Some(&profile), std::slice::from_ref(&skill)).is_none()
        );
    }

    #[test]
    fn portable_bundled_skills_fall_back_to_session_prompt_only_when_mounts_are_not_consumed() {
        let registry = CliToolRegistry::with_builtin_adapters();
        let fallback = |cli_tool, runtime| {
            uses_portable_skill_session_prompt_fallback(&registry, cli_tool, runtime)
        };

        // docs/110 批 1：本机消费了挂载的 CLI 一律不回退（否则同一技能出现两遍），
        // 包括此前被 PiSkill 压掉回退、现在改走 `--skill` 的 pi。
        for cli_tool in [
            CliTool::Claude,
            CliTool::Codex,
            CliTool::Grok,
            CliTool::Opencode,
            CliTool::Pi,
            CliTool::Omp,
            CliTool::Kimi,
            CliTool::Cursor,
            CliTool::Antigravity,
            CliTool::Freehand,
            // 没有挂载也没有提示词通道：什么都送不到（如实标 None）
            CliTool::Jcode,
            CliTool::Gemini,
            CliTool::None,
        ] {
            assert!(
                !fallback(cli_tool, "local"),
                "{cli_tool:?} should not use the session-prompt fallback locally"
            );
        }
        // WSL / SSH 不经 adapter、不传挂载：有提示词通道的仍走回退。
        assert!(fallback(CliTool::Grok, "wsl"));
        assert!(fallback(CliTool::Grok, "ssh"));
        assert!(!fallback(CliTool::Claude, "wsl"));
        assert!(!fallback(CliTool::Codex, "wsl"));
        // agy 的提示词通道（staging 里的 SessionStart hook）只在本机：WSL / SSH 回退了也送不到
        assert!(!fallback(CliTool::Antigravity, "wsl"));
        assert!(!fallback(CliTool::Antigravity, "ssh"));
    }

    #[test]
    fn session_only_adapter_receives_selected_portable_bundled_skills() {
        let (service, temp_dir) = terminal_service_for_test_with_registry(Arc::new(
            CliToolRegistry::with_builtin_adapters(),
        ));
        let resource_dir = temp_dir.path().join("resource");
        let templates_dir = resource_dir
            .join("resources")
            .join("claude-bundle")
            .join("default-skills");
        std::fs::create_dir_all(&templates_dir).unwrap();
        std::fs::write(
            templates_dir.join("manifest.json"),
            r#"{
                "schemaVersion": 2,
                "namespace": "ccpanes",
                "skills": [{
                    "name": "dispatch-task",
                    "file": "dispatch-task.md",
                    "delivery": {
                        "portable": true,
                        "modes": ["sessionPrompt"],
                        "requiresCcpanesMcp": true
                    }
                }]
            }"#,
        )
        .unwrap();
        std::fs::write(
            templates_dir.join("dispatch-task.md"),
            "---\nname: ccpanes-dispatch-task\n---\n# Dispatch\nUse the shared protocol.",
        )
        .unwrap();
        service.set_sidecar_resource_dir(resource_dir);

        // Grok 本机消费挂载（1.0.x 链接进 .grok/skills，旧版 --plugin-dir），只在 WSL 这种不经 adapter 的运行时回退。
        let prompt = service
            .portable_bundled_skill_prompt(CliTool::Grok, "wsl", None, true)
            .expect("Grok over WSL should receive the session-prompt fallback");
        assert!(prompt.contains("## ccpanes-dispatch-task\n# Dispatch"));
        assert!(service
            .portable_bundled_skill_prompt(CliTool::Grok, "wsl", None, false)
            .is_none());
        assert!(service
            .portable_bundled_skill_prompt(CliTool::Grok, "local", None, true)
            .is_none());
        assert!(service
            .portable_bundled_skill_prompt(CliTool::Codex, "local", None, true)
            .is_none());
    }

    /// 测试用：按 CLI 取内置适配器拼远端命令。
    #[allow(clippy::too_many_arguments)]
    fn ssh_remote_command(
        ssh: &SshConnectionInfo,
        cli_tool: CliTool,
        provider_env: &HashMap<String, String>,
        provider: Option<&CliProvider>,
        yolo_mode: bool,
        session_env: &HashMap<String, String>,
        secrets_out_of_band: bool,
        adapter_options: &HashMap<String, serde_json::Value>,
    ) -> (String, Vec<(String, String)>) {
        let registry = CliToolRegistry::with_builtin_adapters();
        TerminalService::build_ssh_remote_command(
            "ssh-test",
            ssh,
            registry
                .get(cli_tool.as_id())
                .map(|adapter| adapter.as_ref()),
            provider_env,
            provider,
            yolo_mode,
            session_env,
            secrets_out_of_band,
            adapter_options,
        )
        .unwrap()
    }

    fn ssh_home_target() -> SshConnectionInfo {
        SshConnectionInfo {
            host: "example.com".to_string(),
            port: 22,
            user: Some("dev".to_string()),
            remote_path: "~".to_string(),
            identity_file: None,
            machine_id: None,
            auth_method: None,
        }
    }

    /// 远端命令逐个 CLI 写明：(CLI, 普通, YOLO)。可执行名是裸名，不是工具 id。
    #[test]
    fn ssh_remote_command_applies_yolo_and_codex_semantics() {
        let rows = [
            (CliTool::None, "exec $SHELL -l", "exec $SHELL -l"),
            (
                CliTool::Claude,
                "exec claude",
                "exec claude '--dangerously-skip-permissions'",
            ),
            // 非 YOLO 用 --full-auto；YOLO 换成 bypass（已蕴含 full-auto，故有意不叠加）
            (
                CliTool::Codex,
                "exec codex '--full-auto'",
                "exec codex '--dangerously-bypass-approvals-and-sandbox'",
            ),
            (
                CliTool::Gemini,
                "exec gemini",
                "exec gemini '--approval-mode=yolo'",
            ),
            (CliTool::Kimi, "exec kimi", "exec kimi '--yolo'"),
            (
                CliTool::Cursor,
                "exec cursor-agent",
                "exec cursor-agent '--force'",
            ),
            // YOLO 靠本机写的会话配置实现，SSH 送不过去：不带参数，由 launch_args 上报已丢弃
            (CliTool::Opencode, "exec opencode", "exec opencode"),
            (CliTool::Grok, "exec grok", "exec grok '--always-approve'"),
            (
                CliTool::Antigravity,
                "exec agy",
                "exec agy '--dangerously-skip-permissions'",
            ),
            (
                CliTool::Jcode,
                "exec jcode '--no-update'",
                "exec jcode '--no-update'",
            ),
            (CliTool::Kiro, "exec kiro-cli", "exec kiro-cli"),
            (CliTool::Fx, "exec fx", "exec fx"),
            (CliTool::Muse, "exec muse", "exec muse"),
            (CliTool::Freehand, "exec freehand", "exec freehand"),
        ];
        let none = HashMap::new();
        for (cli_tool, plain, yolo) in rows {
            for (yolo_mode, expected) in [(false, plain), (true, yolo)] {
                let (command, _) = ssh_remote_command(
                    &ssh_home_target(),
                    cli_tool,
                    &HashMap::new(),
                    None,
                    yolo_mode,
                    &HashMap::new(),
                    true,
                    &none,
                );
                assert_eq!(command, expected, "{cli_tool:?} yolo={yolo_mode}");
            }
        }
    }

    /// 托管 Codex 经 SSH：密钥只在带外环境里，参数里只有变量名。
    #[test]
    fn ssh_managed_codex_keeps_the_key_out_of_the_command() {
        let provider = CliProvider {
            id: "relay".to_string(),
            name: "Relay".to_string(),
            provider_type: "open_ai".to_string(),
            api_key: Some("sk-ssh-secret".to_string()),
            base_url: Some("https://relay.example/v1".to_string()),
            ..Default::default()
        };
        let (command, secrets) = ssh_remote_command(
            &ssh_home_target(),
            CliTool::Codex,
            &HashMap::new(),
            Some(&provider),
            true,
            &HashMap::new(),
            true,
            &HashMap::new(),
        );
        assert!(!command.contains("sk-ssh-secret"), "{command}");
        assert!(command.contains("https://relay.example/v1"), "{command}");
        assert_eq!(secrets.len(), 1);
        assert_eq!(secrets[0].1, "sk-ssh-secret");
        assert!(command.contains(&secrets[0].0), "{command}");
    }

    /// SSH 没接上的选项不进远端命令，但会出现在上报清单里。
    #[test]
    fn ssh_reports_options_it_does_not_forward() {
        let options = HashMap::from([
            ("effort".to_string(), serde_json::json!("high")),
            ("extraArgs".to_string(), serde_json::json!(["--foo"])),
        ]);
        let (command, _) = ssh_remote_command(
            &ssh_home_target(),
            CliTool::Grok,
            &HashMap::new(),
            None,
            false,
            &HashMap::new(),
            true,
            &options,
        );
        assert_eq!(command, "exec grok");
        let requested = LaunchArgsInput {
            resume_id: Some("res-1"),
            initial_prompt: Some("hello"),
            ..LaunchArgsInput::new(launch_args::LaunchRuntime::Ssh, "~", &options)
        };
        assert_eq!(
            requested.dropped(SSH_UNFORWARDED_OPTIONS),
            ["resume", "prompt", "effort", "extraArgs"]
        );
    }

    #[test]
    fn should_issue_session_id_follows_adapter_capability() {
        let registry = CliToolRegistry::with_builtin_adapters();

        // claude / grok 声明支持发号；codex 走 OSC 捕获通道，不发号。
        assert!(TerminalService::should_issue_session_id(
            &registry,
            CliTool::Claude,
            None
        ));
        assert!(TerminalService::should_issue_session_id(
            &registry,
            CliTool::Grok,
            None
        ));
        assert!(!TerminalService::should_issue_session_id(
            &registry,
            CliTool::Codex,
            None
        ));
        // resume 场景复用原 id，一律不发号。
        assert!(!TerminalService::should_issue_session_id(
            &registry,
            CliTool::Claude,
            Some("existing-id")
        ));
        // 未注册的 CLI（None）不发号。
        assert!(!TerminalService::should_issue_session_id(
            &registry,
            CliTool::None,
            None
        ));
    }

    /// `echo` = 「真 cooked（ECHO && ICANON）」。`None` 表示无从判断——非 Unix /
    /// SSH 通道就是这种，
    /// 抑制逻辑此时必须放行，不能拿"不知道"当"回显开着"。
    #[derive(Default)]
    struct FakePtyProcess {
        echo: Option<bool>,
        kill_fails: bool,
    }

    impl PtyProcess for FakePtyProcess {
        fn resize(&self, _cols: u16, _rows: u16) -> Result<()> {
            Ok(())
        }

        fn pid(&self) -> u32 {
            1
        }

        fn wait(&self) -> Result<std::process::ExitStatus> {
            Err(anyhow!("fake process does not wait"))
        }

        fn kill(&self) -> Result<()> {
            if self.kill_fails {
                return Err(anyhow!("kill refused"));
            }
            Ok(())
        }

        fn cooked_echo_enabled(&self) -> Option<bool> {
            self.echo
        }
    }

    struct RecordingWriter {
        writes: Arc<Mutex<Vec<String>>>,
    }

    impl Write for RecordingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.writes
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .push(String::from_utf8_lossy(buf).to_string());
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    pub(super) fn terminal_service_for_test() -> (Arc<TerminalService>, tempfile::TempDir) {
        terminal_service_for_test_with_registry(Arc::new(CliToolRegistry::new()))
    }

    fn terminal_service_for_test_with_registry(
        cli_registry: Arc<CliToolRegistry>,
    ) -> (Arc<TerminalService>, tempfile::TempDir) {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let app_paths = Arc::new(AppPaths::new(Some(
            temp_dir.path().to_string_lossy().to_string(),
        )));
        let service = Arc::new(TerminalService::new(
            Arc::new(SettingsService::new_with_config_path(
                app_paths.data_dir().join("config.toml"),
            )),
            Arc::new(ProviderService::new(app_paths.providers_path())),
            app_paths,
            cli_registry.clone(),
            Arc::new(ProjectCliHooksService::new(cli_registry)),
            Arc::new(SshCredentialService::new_memory()),
        ));
        (service, temp_dir)
    }

    #[test]
    fn remote_mcp_support_matches_each_cli() {
        use crate::models::shared_mcp::SharedMcpRemote;
        let registry = CliToolRegistry::with_builtin_adapters();
        let profile = |cli: CliTool| registry.injection_profile(cli.as_id());
        let remote = |transport: &str, header: bool| SharedMcpRemote {
            url: "https://example.com/mcp".to_string(),
            transport: transport.to_string(),
            headers: if header {
                HashMap::from([("Authorization".to_string(), "x".to_string())])
            } else {
                HashMap::new()
            },
        };
        assert!(remote_mcp_supported(
            &remote("sse", true),
            &profile(CliTool::Claude),
            "local"
        ));
        assert!(remote_mcp_supported(
            &remote("http", true),
            &profile(CliTool::Codex),
            "local"
        ));
        assert!(!remote_mcp_supported(
            &remote("sse", false),
            &profile(CliTool::Codex),
            "local"
        ));
        // docs/110 批 2：jcode 放开 http，opencode 放开请求头（SSE 仍不支持）
        assert!(remote_mcp_supported(
            &remote("http", false),
            &profile(CliTool::Jcode),
            "local"
        ));
        assert!(remote_mcp_supported(
            &remote("http", true),
            &profile(CliTool::Opencode),
            "local"
        ));
        assert!(!remote_mcp_supported(
            &remote("sse", false),
            &profile(CliTool::Opencode),
            "local"
        ));
        assert!(remote_mcp_supported(
            &remote("http", false),
            &profile(CliTool::Opencode),
            "local"
        ));
        assert!(!remote_mcp_supported(
            &remote("http", true),
            &profile(CliTool::Claude),
            "wsl"
        ));
        assert!(remote_mcp_supported(
            &remote("http", false),
            &profile(CliTool::Claude),
            "wsl"
        ));
    }

    #[test]
    fn effective_shared_mcp_urls_prefer_override_and_preserve_empty_state() {
        let (service, temp_dir) = terminal_service_for_test();
        let shared_paths = AppPaths::new(Some(temp_dir.path().to_string_lossy().to_string()));
        let shared_service = Arc::new(SharedMcpService::new(&shared_paths));
        service.set_shared_mcp_service(shared_service.clone());

        let fallback = service.resolve_effective_shared_mcp_urls(
            Some(shared_service.as_ref()),
            None,
            None,
            CliTool::Claude,
            "local",
            false,
        );
        assert!(
            fallback.is_empty(),
            "empty running map should be the fallback"
        );

        let pushed = HashMap::from([
            (
                "wechat".to_string(),
                "http://127.0.0.1:3100/mcp".to_string(),
            ),
            (
                "chrome".to_string(),
                "http://127.0.0.1:3106/mcp".to_string(),
            ),
        ]);
        service.set_shared_mcp_url_override(Some(pushed.clone()));
        assert_eq!(
            service.resolve_effective_shared_mcp_urls(
                Some(shared_service.as_ref()),
                None,
                None,
                CliTool::Claude,
                "local",
                false,
            ),
            pushed
        );

        service.set_shared_mcp_url_override(Some(HashMap::new()));
        assert!(service
            .resolve_effective_shared_mcp_urls(
                Some(shared_service.as_ref()),
                None,
                None,
                CliTool::Claude,
                "local",
                false,
            )
            .is_empty());
    }

    /// docs/113：hub 投递只在启动档选了 hub、MCP 没全关、CLI 描述支持且运行时为本机时生效。
    #[test]
    fn mcp_hub_applies_only_for_hub_delivery_on_supported_combinations() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let profiles = LaunchProfileService::new(temp_dir.path().join("launch-profiles.json"));
        let make = |name: &str, mode, delivery| {
            profiles
                .create_profile(crate::models::launch_profile::LaunchProfileDraft {
                    name: Some(name.to_string()),
                    alias: None,
                    description: None,
                    provider_id: None,
                    provider_account_id: None,
                    model_id: None,
                    adapter_options: HashMap::new(),
                    target_tools: vec![],
                    target_runtime: None,
                    yolo_mode: false,
                    mcp_policy: crate::models::launch_profile::LaunchProfileMcpPolicy {
                        mode,
                        delivery,
                        ..Default::default()
                    },
                    skill_policy: Default::default(),
                    native_overrides: Default::default(),
                    is_default: false,
                })
                .expect("create profile")
        };
        let hub = make("hub", LaunchProfileMcpMode::Default, McpDelivery::Hub);
        let direct = make("direct", LaunchProfileMcpMode::Default, McpDelivery::Direct);
        let off = make("off", LaunchProfileMcpMode::Disabled, McpDelivery::Hub);
        let registry = cc_cli_adapters::CliToolRegistry::with_builtin_adapters();
        let claude = registry.injection_profile("claude");
        let codex = registry.injection_profile("codex");
        let gemini = registry.injection_profile("gemini");

        assert!(launch_uses_mcp_hub(Some(&hub), &claude, "local"));
        assert!(launch_uses_mcp_hub(Some(&hub), &codex, "local"));
        assert!(!launch_uses_mcp_hub(Some(&hub), &claude, "wsl"));
        assert!(!launch_uses_mcp_hub(Some(&hub), &gemini, "local"));
        assert!(!launch_uses_mcp_hub(Some(&direct), &claude, "local"));
        assert!(!launch_uses_mcp_hub(Some(&off), &claude, "local"));
        assert!(!launch_uses_mcp_hub(None, &claude, "local"));
    }

    #[test]
    fn effective_shared_mcp_urls_keep_profile_filtering_for_override() {
        let (service, temp_dir) = terminal_service_for_test();
        let profile_service = Arc::new(LaunchProfileService::new(
            temp_dir.path().join("launch-profiles.json"),
        ));
        let profile = profile_service
            .create_profile(crate::models::launch_profile::LaunchProfileDraft {
                name: Some("Disable one shared MCP".to_string()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: HashMap::new(),
                target_tools: vec!["claude".to_string()],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: crate::models::launch_profile::LaunchProfileMcpPolicy {
                    disabled_server_ids: vec!["disabled".to_string()],
                    ..Default::default()
                },
                skill_policy: Default::default(),
                native_overrides: Default::default(),
                is_default: false,
            })
            .expect("create launch profile");
        service.set_launch_profile_service(profile_service);
        service.set_shared_mcp_url_override(Some(HashMap::from([
            (
                "enabled-a".to_string(),
                "http://127.0.0.1:3100/mcp".to_string(),
            ),
            (
                "disabled".to_string(),
                "http://127.0.0.1:3101/mcp".to_string(),
            ),
            (
                "enabled-b".to_string(),
                "http://127.0.0.1:3102/mcp".to_string(),
            ),
        ])));

        let resolved = service.resolve_effective_shared_mcp_urls(
            None,
            Some(&profile.id),
            None,
            CliTool::Claude,
            "local",
            false,
        );
        assert_eq!(resolved.len(), 2);
        assert!(!resolved.contains_key("disabled"));
        assert!(resolved.contains_key("enabled-a"));
        assert!(resolved.contains_key("enabled-b"));
    }

    #[test]
    fn kill_reason_serde_roundtrip_and_unknown_fallback() {
        assert_eq!(
            serde_json::to_string(&KillReason::OrphanReclaim).unwrap(),
            r#""orphan-reclaim""#
        );
        assert_eq!(
            serde_json::from_str::<KillReason>(r#""daemon-reaper""#).unwrap(),
            KillReason::DaemonReaper
        );
        // 未来新增的 reason 字符串必须落 Unknown 而不是反序列化失败
        assert_eq!(
            serde_json::from_str::<KillReason>(r#""provider-switch""#).unwrap(),
            KillReason::Unknown
        );

        assert_eq!(KillReason::parse(Some("mcp")), KillReason::Mcp);
        assert_eq!(KillReason::parse(Some("user-close")), KillReason::UserClose);
        assert_eq!(KillReason::parse(Some("bogus")), KillReason::Unknown);
        assert_eq!(KillReason::parse(None), KillReason::Unknown);
        assert_eq!(KillReason::OrphanReclaim.as_str(), "orphan-reclaim");
    }

    /// 合批规格模拟：与 `spawn_pty` 里的批量合并线程同构（16KB 阈值 / 超时 /
    /// 断开三条刷出路径），返回每次 emit 的 `(data, end_seq)`。
    ///
    /// 真身是 `spawn_pty` 内联的 `thread::spawn` 闭包，取不出来单测，故在这里
    /// 锁规格，另配一条扫源码守卫盯住接线。
    fn simulate_output_batching(chunks: Vec<(&str, Option<u64>)>) -> Vec<(String, Option<u64>)> {
        const BATCH_SIZE_THRESHOLD: usize = 16384;

        let mut emits = Vec::new();
        let mut batch = String::new();
        let mut batch_end_seq: Option<u64> = None;

        for (data, end_seq) in chunks {
            batch.push_str(data);
            batch_end_seq = end_seq;
            if batch.len() >= BATCH_SIZE_THRESHOLD {
                emits.push((std::mem::take(&mut batch), batch_end_seq.take()));
            }
        }
        // 收尾等价于 timeout / disconnected 两条路径
        if !batch.is_empty() {
            emits.push((std::mem::take(&mut batch), batch_end_seq.take()));
        }
        emits
    }

    /// 不变式：`batch_end_seq` 恒等于**批内最后一个 chunk** 的 end seq。
    ///
    /// 这是「前端见到的任何 endSeq 必落 chunk 边界」的上游保证——checkpoint
    /// 的 anchor 就锚在这个 seq 上。若合批取成了首个 chunk 的 seq（或不更新），
    /// anchor 会指到批中段的字节位置：daemon 侧按 anchor 裁 delta 时要么少发
    /// （画面缺一段）要么多发（重复渲染），且**只在一批装进多个 chunk 时**发生
    /// ——低吞吐时一批一 chunk，测不出来，正好躲过日常使用。
    #[test]
    fn batch_end_seq_is_always_the_last_chunk_in_the_batch() {
        // 低吞吐：每个 chunk 各自成批，end seq 逐一对应
        let emits = simulate_output_batching(vec![("a", Some(1)), ("b", Some(2))]);
        assert_eq!(
            emits,
            vec![("ab".to_string(), Some(2))],
            "同批多 chunk 必须取最后一个 chunk 的 seq"
        );

        // 跨越 16KB 阈值：第一批在阈值处刷出，其 end seq 是让它越线的那个 chunk
        let big = "x".repeat(16384);
        let emits = simulate_output_batching(vec![
            ("head", Some(10)),
            (big.as_str(), Some(11)),
            ("tail", Some(12)),
        ]);
        assert_eq!(emits.len(), 2);
        assert_eq!(emits[0].1, Some(11), "阈值批的 seq 必须是越线的那个 chunk");
        assert_eq!(emits[1].1, Some(12), "残留批的 seq 是最后一个 chunk");
        assert_eq!(
            emits.iter().map(|(data, _)| data.len()).sum::<usize>(),
            "head".len() + big.len() + "tail".len(),
            "合批不得丢字节"
        );

        // 旧 daemon 不发 seq：末位为 None 时整批就是 None，不得回退到前一个
        // chunk 的 seq——那会让 anchor 指向本批没覆盖到的位置。
        let emits = simulate_output_batching(vec![("a", Some(1)), ("b", None)]);
        assert_eq!(emits, vec![("ab".to_string(), None)]);
    }

    /// 接线守卫：三条刷出路径都必须 `batch_end_seq.take()`。
    /// 少 take 一处，下一批会带着上一批的 seq 发出（陈旧 anchor）。
    #[test]
    fn all_three_batch_flush_paths_take_the_batch_end_seq() {
        let source = include_str!("terminal_service.rs");
        // 切的是**测试模块**的起点，不是任意 `#[cfg(test)]`——production 段里
        // 允许有 `#[cfg(test)]` 的测试辅助方法（如 `*_for_test` 读取器），
        // 用裸属性切会在第一个辅助方法处提前截断，让本守卫报
        // 「batching thread must exist」而看着像批处理线程被删了。
        let production = source
            .split("#[cfg(test)]\nmod tests {")
            .next()
            .expect("production section");
        let batching = production
            .split("let mut batch_end_seq: Option<u64> = None;")
            .nth(1)
            .expect("batching thread must exist")
            .split("// Codex 会话")
            .next()
            .expect("batching thread body");

        assert_eq!(
            batching.matches("batch_end_seq.take()").count(),
            3,
            "三条刷出路径（16KB 阈值 / 超时 / 断开）都必须 take，少一处就发陈旧 anchor"
        );
        assert_eq!(
            batching.matches("batch_end_seq = ").count(),
            2,
            "recv 与排空 try_recv 两处都必须更新为最新 chunk 的 seq"
        );
    }

    /// KillReason 穷举守卫（同 boundary_events 的 origin 表手法）。
    ///
    /// `parse` 的 `_ => Unknown` 兜底会把**漏接的新变体**静默吞成 Unknown：
    /// 加了变体、`as_str` 也写了，但忘了在 `parse` 加分支——kill 事件带着
    /// 正确的字符串跨进程发出去，收端解析成 Unknown，前端于是按「来源不明」
    /// 处理（该关的标签不关 / 该留的留不住），全程零报错。
    /// 这张表逼着新增变体时同步两侧：往枚举加一项而不更表，穷举检查即失败。
    #[test]
    fn kill_reason_parse_and_as_str_round_trip_for_every_variant() {
        let all = [
            (KillReason::UserClose, "user-close"),
            (KillReason::Mcp, "mcp"),
            (KillReason::OrphanReclaim, "orphan-reclaim"),
            (KillReason::DaemonReaper, "daemon-reaper"),
            (KillReason::LaunchTimeout, "launch-timeout"),
            (KillReason::Relaunch, "relaunch"),
            (KillReason::Unknown, "unknown"),
        ];

        for (reason, text) in all {
            assert_eq!(reason.as_str(), text, "{reason:?} 的 as_str 不匹配");
            // Unknown 的 as_str 是 "unknown"，但它不是可解析的输入词——
            // 它就是兜底本身，parse 回来仍是 Unknown，往返闭合。
            assert_eq!(
                KillReason::parse(Some(text)),
                reason,
                "{reason:?} 的 parse↔as_str 往返断裂：新变体八成漏加 parse 分支"
            );
            // serde 侧同款往返（kebab-case 与 as_str 必须一致，跨进程靠它）
            assert_eq!(
                serde_json::to_string(&reason).unwrap(),
                format!("\"{text}\""),
                "{reason:?} 的 serde 表示与 as_str 不一致"
            );
            assert_eq!(
                serde_json::from_str::<KillReason>(&format!("\"{text}\"")).unwrap(),
                reason
            );
        }

        // 穷举性检查：`match` 覆盖全部变体，新增变体不更新上表就编译不过。
        fn assert_exhaustive(reason: KillReason) -> &'static str {
            match reason {
                KillReason::UserClose => "user-close",
                KillReason::Mcp => "mcp",
                KillReason::OrphanReclaim => "orphan-reclaim",
                KillReason::DaemonReaper => "daemon-reaper",
                KillReason::LaunchTimeout => "launch-timeout",
                KillReason::Relaunch => "relaunch",
                KillReason::Unknown => "unknown",
            }
        }
        for (reason, text) in all {
            assert_eq!(assert_exhaustive(reason), text);
        }
        assert_eq!(
            all.len(),
            7,
            "新增了 KillReason 变体：请同步补进本表与 parse/as_str 两侧"
        );
    }

    #[test]
    fn kill_with_reason_keeps_not_found_semantics_for_missing_session() {
        let (service, _temp_dir) = terminal_service_for_test();

        let error = service
            .kill_with_reason("missing-session", KillReason::OrphanReclaim)
            .expect_err("missing session must error");

        assert!(matches!(error, AppError::NotFound(_)));
    }

    /// docs/123 S4 review MUST-FIX 2: `kill_and_confirm` reports the real kill
    /// result and only calls a kill confirmed once the exit code is recorded.
    #[test]
    fn kill_and_confirm_needs_a_successful_kill_and_an_observed_exit() {
        use crate::services::KillConfirmation;
        let within = Duration::from_millis(30);
        let (service, _temp_dir) = terminal_service_for_test();

        install_recording_session(&service, "no-exit", Arc::new(Mutex::new(Vec::new())));
        assert!(matches!(
            service.kill_and_confirm("no-exit", KillReason::LaunchTimeout, within),
            Ok(KillConfirmation::Unconfirmed(_))
        ));

        install_recording_session(&service, "exited", Arc::new(Mutex::new(Vec::new())));
        *service.sessions.lock().unwrap()["exited"]
            .exit_code
            .lock()
            .unwrap() = Some(137);
        assert_eq!(
            service
                .kill_and_confirm("exited", KillReason::LaunchTimeout, within)
                .unwrap(),
            KillConfirmation::Exited(137)
        );

        install_recording_session(&service, "refused", Arc::new(Mutex::new(Vec::new())));
        {
            let mut sessions = service.sessions.lock().unwrap();
            let session = sessions.get_mut("refused").unwrap();
            session.process = Arc::new(FakePtyProcess {
                kill_fails: true,
                ..Default::default()
            });
            *session.exit_code.lock().unwrap() = Some(0);
        }
        let refused = service
            .kill_and_confirm("refused", KillReason::LaunchTimeout, within)
            .unwrap();
        assert!(
            matches!(&refused, KillConfirmation::Unconfirmed(why) if why.contains("kill refused")),
            "{refused:?}"
        );
        assert!(matches!(
            service.kill_and_confirm("missing", KillReason::LaunchTimeout, within),
            Err(AppError::NotFound(_))
        ));
    }

    #[test]
    fn kill_with_reason_forces_state_machine_to_exited() {
        let (service, _temp_dir) = terminal_service_for_test();
        let state_machine = Arc::new(crate::services::SessionStateMachine::new());
        service.set_state_machine(state_machine.clone());
        install_recording_session(&service, "session-kill", Arc::new(Mutex::new(Vec::new())));
        state_machine.on_event(
            "session-kill",
            &cc_cli_adapters::CcPaneEvent::PromptBefore,
            None,
            &serde_json::json!({}),
        );

        service
            .kill_with_reason("session-kill", KillReason::Mcp)
            .expect("kill session");

        assert_eq!(
            state_machine
                .snapshot("session-kill")
                .expect("state entry")
                .status,
            SessionStatus::Exited
        );
    }

    fn managed_pi_state_cleanup_for_test(
        data_dir: &std::path::Path,
        session_id: &str,
    ) -> (PiManagedStateCleanup, PathBuf) {
        let state_dir = cc_cli_adapters::pi_managed_state_dir(data_dir, session_id);
        std::fs::create_dir_all(&state_dir).expect("create managed Pi state directory");
        std::fs::write(state_dir.join("state.json"), "test").expect("write managed Pi state");
        (
            PiManagedStateCleanup::new(data_dir.to_path_buf(), session_id),
            state_dir,
        )
    }

    #[test]
    fn pending_pi_managed_state_cleanup_removes_pre_registration_state() {
        let (_service, temp_dir) = terminal_service_for_test();
        let (cleanup, state_dir) =
            managed_pi_state_cleanup_for_test(temp_dir.path(), "pending-pi-state");

        {
            let _pending = PendingPiManagedStateCleanup::new(Some(cleanup));
            assert!(state_dir.is_dir());
        }

        assert!(!state_dir.exists());
    }

    #[test]
    fn kill_with_reason_cleans_managed_pi_state() {
        let (service, temp_dir) = terminal_service_for_test();
        let (cleanup, state_dir) = managed_pi_state_cleanup_for_test(temp_dir.path(), "pi-kill");
        install_recording_session_with_launch_id_and_cleanup(
            &service,
            "pi-kill",
            Arc::new(Mutex::new(Vec::new())),
            None,
            Some(cleanup),
        );

        service
            .kill_with_reason("pi-kill", KillReason::UserClose)
            .expect("kill managed Pi session");

        assert!(!state_dir.exists());
    }

    #[test]
    fn cleanup_all_cleans_managed_pi_state() {
        let (service, temp_dir) = terminal_service_for_test();
        let (cleanup, state_dir) =
            managed_pi_state_cleanup_for_test(temp_dir.path(), "pi-cleanup-all");
        install_recording_session_with_launch_id_and_cleanup(
            &service,
            "pi-cleanup-all",
            Arc::new(Mutex::new(Vec::new())),
            None,
            Some(cleanup),
        );

        service.cleanup_all();

        assert!(!state_dir.exists());
    }

    fn write_orchestrator_manifest(data_dir: &std::path::Path, port: u16, token: &str) {
        std::fs::write(
            data_dir.join(ORCHESTRATOR_MANIFEST_FILE),
            format!(
                r#"{{"mcpServers":{{"ccpanes":{{"type":"http","url":"http://127.0.0.1:{port}/mcp?token={token}","headers":{{"Authorization":"Bearer {token}"}}}}}}}}"#
            ),
        )
        .expect("write orchestrator manifest");
    }

    #[test]
    fn healthy_orchestrator_info_drops_an_endpoint_without_a_health_responder() {
        let (service, _temp_dir) = terminal_service_for_test();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind test port");
        let port = listener.local_addr().expect("listener addr").port();
        // Keep ownership until the probe finishes. Closing an ephemeral port lets
        // a parallel test immediately bind a healthy responder to the same port.

        service.set_orchestrator_info(port, "token".to_string());

        assert!(service.healthy_orchestrator_info().is_none());
        assert!(service
            .orchestrator_info
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_none());
        drop(listener);
    }

    /// 起一个只回 `/api/health` → `{"status":"ok"}` 的极简 HTTP 监听器，
    /// 供 reachability 探针把它识别为「我们自己的 orchestrator」。线程随进程存活。
    fn spawn_health_listener() -> u16 {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind health port");
        let port = listener.local_addr().expect("listener addr").port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0_u8; 512];
                let _ = stream.read(&mut buf);
                let body = "{\"status\":\"ok\"}";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        port
    }

    #[test]
    fn healthy_orchestrator_info_keeps_reachable_port() {
        let (service, _temp_dir) = terminal_service_for_test();
        let port = spawn_health_listener();

        service.set_orchestrator_info(port, "token".to_string());

        let info = service
            .healthy_orchestrator_info()
            .expect("reachable orchestrator info");
        assert_eq!(info.port, port);
        assert_eq!(info.token, "token");
    }

    #[test]
    fn healthy_orchestrator_info_falls_back_to_manifest() {
        let (service, temp_dir) = terminal_service_for_test();
        let port = spawn_health_listener();
        write_orchestrator_manifest(temp_dir.path(), port, "manifest-token");

        let info = service
            .healthy_orchestrator_info()
            .expect("manifest orchestrator info");
        assert_eq!(info.port, port);
        assert_eq!(info.token, "manifest-token");
        assert_eq!(
            service
                .orchestrator_info
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_ref()
                .map(|info| info.token.as_str()),
            Some("manifest-token")
        );
    }

    #[test]
    fn healthy_orchestrator_info_prefers_fresh_manifest_over_stale_cache() {
        let (service, temp_dir) = terminal_service_for_test();
        let stale_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind stale port");
        let stale_port = stale_listener.local_addr().expect("listener addr").port();
        drop(stale_listener);
        service.set_orchestrator_info(stale_port, "stale-token".to_string());

        let port = spawn_health_listener();
        write_orchestrator_manifest(temp_dir.path(), port, "manifest-token");

        let info = service
            .healthy_orchestrator_info()
            .expect("manifest orchestrator info");
        assert_eq!(info.port, port);
        assert_eq!(info.token, "manifest-token");
    }

    #[test]
    fn healthy_orchestrator_info_manifest_wins_same_port_token_rotation() {
        let (service, temp_dir) = terminal_service_for_test();
        let port = spawn_health_listener();
        service.set_orchestrator_info(port, "old-token".to_string());
        write_orchestrator_manifest(temp_dir.path(), port, "new-token");

        let info = service
            .healthy_orchestrator_info()
            .expect("manifest orchestrator info");
        assert_eq!(info.port, port);
        assert_eq!(info.token, "new-token");
    }

    pub(super) fn install_recording_session(
        service: &TerminalService,
        session_id: &str,
        writes: Arc<Mutex<Vec<String>>>,
    ) {
        install_recording_session_with_launch_id(service, session_id, writes, None);
    }

    fn set_recording_session_paste_ready(service: &TerminalService, session_id: &str) {
        let sessions = service
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        sessions
            .get(session_id)
            .expect("recording session")
            .paste_ready
            .store(true, Ordering::Release);
    }

    fn install_recording_session_with_launch_id(
        service: &TerminalService,
        session_id: &str,
        writes: Arc<Mutex<Vec<String>>>,
        launch_id: Option<&str>,
    ) {
        install_recording_session_with_launch_id_and_cleanup(
            service, session_id, writes, launch_id, None,
        );
    }

    fn install_recording_session_with_launch_id_and_cleanup(
        service: &TerminalService,
        session_id: &str,
        writes: Arc<Mutex<Vec<String>>>,
        launch_id: Option<&str>,
        managed_pi_state_cleanup: Option<PiManagedStateCleanup>,
    ) {
        install_recording_session_with_echo(
            service,
            session_id,
            writes,
            launch_id,
            managed_pi_state_cleanup,
            None,
        );
    }

    fn install_recording_session_with_echo(
        service: &TerminalService,
        session_id: &str,
        writes: Arc<Mutex<Vec<String>>>,
        launch_id: Option<&str>,
        managed_pi_state_cleanup: Option<PiManagedStateCleanup>,
        pty_echo: Option<bool>,
    ) {
        install_recording_session_full(
            service,
            session_id,
            writes,
            launch_id,
            managed_pi_state_cleanup,
            pty_echo,
            CliTool::None,
        );
    }

    /// `session_cli_tool` 决定 submit 时是否把目标当作带 composer 的 TUI。
    fn install_recording_session_full(
        service: &TerminalService,
        session_id: &str,
        writes: Arc<Mutex<Vec<String>>>,
        launch_id: Option<&str>,
        managed_pi_state_cleanup: Option<PiManagedStateCleanup>,
        pty_echo: Option<bool>,
        session_cli_tool: CliTool,
    ) {
        let writer_tx =
            spawn_terminal_writer(session_id.to_string(), Box::new(RecordingWriter { writes }))
                .unwrap();
        service
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(
                session_id.to_string(),
                TerminalSession {
                    launch_id: launch_id.map(str::to_string),
                    project_path: "/repo".to_string(),
                    runtime_kind: "local".to_string(),
                    wsl_distro: None,
                    cli_tool: session_cli_tool,
                    process: Arc::new(FakePtyProcess {
                        echo: pty_echo,
                        ..Default::default()
                    }),
                    writer_tx,
                    status: Arc::new(Mutex::new(SessionStatus::Idle)),
                    hook_updated_at: Arc::new(Mutex::new(None)),
                    exit_code: Arc::new(Mutex::new(None)),
                    last_output_at: Arc::new(Mutex::new(Instant::now())),
                    cancelled: Arc::new(AtomicBool::new(false)),
                    output_buffer: Arc::new(Mutex::new(OutputBuffer::new(10, 1024))),
                    replay_buffer: Arc::new(Mutex::new(ReplayBuffer::new(1024))),
                    paste_ready: Arc::new(AtomicBool::new(false)),
                    output_flow: Arc::new(OutputFlowGate::new()),
                    reader_watch: Arc::new(ReaderIoWatch::new()),
                    managed_pi_state_cleanup,
                    managed_wsl_pi_state_cleanup: None,
                },
            );
    }

    #[test]
    fn terminal_link_context_only_uses_live_session_metadata() {
        let (service, _temp_dir) = terminal_service_for_test();
        install_recording_session(
            &service,
            "session-context",
            Arc::new(Mutex::new(Vec::new())),
        );

        let context = service
            .terminal_link_context("session-context")
            .expect("context query")
            .expect("live context");
        assert_eq!(context.project_path, "/repo");
        assert_eq!(context.runtime_kind, "local");
        assert!(service
            .terminal_link_context("missing")
            .expect("missing query")
            .is_none());

        {
            let sessions = service.sessions.lock().expect("sessions lock");
            let session = sessions.get("session-context").expect("installed session");
            *session.status.lock().expect("status lock") = SessionStatus::Exited;
        }
        assert!(service
            .terminal_link_context("session-context")
            .expect("exited query")
            .is_none());
    }

    #[test]
    fn cancel_launch_before_session_registration_is_consumed_at_next_phase() {
        let (service, _temp_dir) = terminal_service_for_test();
        service
            .cancel_launch("launch-before-session")
            .expect("cancel launch");

        let error = service
            .ensure_launch_active(Some("launch-before-session"), "launch.pty.begin")
            .expect_err("cancel marker must stop the launch");
        let app_error = error
            .downcast_ref::<AppError>()
            .expect("structured launch cancellation");
        assert_eq!(app_error.code(), Some("LAUNCH_CANCELLED"));
        assert!(service
            .ensure_launch_active(Some("launch-before-session"), "launch.pty.begin")
            .is_ok());
    }

    #[test]
    fn cancel_launch_kills_registered_session_once() {
        let (service, _temp_dir) = terminal_service_for_test();
        install_recording_session_with_launch_id(
            &service,
            "session-cancel",
            Arc::new(Mutex::new(Vec::new())),
            Some("launch-cancel"),
        );

        service
            .cancel_launch("launch-cancel")
            .expect("cancel launch");
        assert!(service
            .find_session_id_by_launch_id("launch-cancel")
            .is_none());
        assert!(service.cancel_launch("launch-cancel").is_ok());
    }

    #[test]
    fn duplicate_launch_id_is_rejected_before_second_pty() {
        let (service, _temp_dir) = terminal_service_for_test();
        let first = service
            .reserve_launch(Some("launch-duplicate"))
            .expect("reserve first launch")
            .expect("reservation");
        let error = match service.reserve_launch(Some("launch-duplicate")) {
            Ok(_) => panic!("duplicate launch must be rejected"),
            Err(error) => error,
        };
        let app_error = error
            .downcast_ref::<AppError>()
            .expect("structured duplicate error");
        assert_eq!(app_error.code(), Some("LAUNCH_DUPLICATE"));
        drop(first);
        assert!(service.reserve_launch(Some("launch-duplicate")).is_ok());
    }

    #[test]
    fn pty_fallback_recovers_stale_non_terminal_status_when_hooks_are_silent() {
        assert!(should_apply_pty_status_fallback(
            false,
            SessionStatus::WaitingInput
        ));
        assert!(should_apply_pty_status_fallback(
            false,
            SessionStatus::ToolRunning
        ));
        assert!(!should_apply_pty_status_fallback(
            true,
            SessionStatus::WaitingInput
        ));
        assert!(!should_apply_pty_status_fallback(
            false,
            SessionStatus::Exited
        ));
        assert!(!should_apply_pty_status_fallback(
            false,
            SessionStatus::Error
        ));
    }

    /// Claude 空闲画面被 resize / 焦点上报 / 布局切换重绘出的一帧（最后一行是底栏）。
    const CLAUDE_IDLE_REDRAW_FRAME: &str = "\x1b[2J\x1b[H\u{273b} Saut\u{e9}ed for 52s\r\n\
        \u{2500}\u{2500}\u{2500}\u{2500}\r\n\u{276f} \r\n\u{2500}\u{2500}\u{2500}\u{2500}\r\n  \
        \u{23f5}\u{23f5} bypass permissions on (shift+tab to cycle) \u{b7} \u{2190} 2 agents";

    /// 按读线程的顺序跑一个输出 chunk：推断 → 无人触发判定 → hook 保护 / 写回。
    fn feed_pty_chunk(
        status: &Mutex<SessionStatus>,
        hook_updated_at: &Mutex<Option<Instant>>,
        streak: &mut IdleOutputStreak,
        chunk: &str,
        since_prev_output: Duration,
        input_recent: bool,
        now: Instant,
    ) -> SessionStatus {
        let current = *status.lock().unwrap();
        let inferred = gate_unsolicited_busy(
            current,
            infer_status(chunk),
            since_prev_output,
            input_recent,
            streak,
            now,
        );
        update_pty_status(status, hook_updated_at, false, inferred, now).0
    }

    #[test]
    fn idle_redraw_frame_is_inferred_busy_without_the_gate() {
        // 证据：这一帧单看文本就是 Active——修复前每次重绘都把空闲会话推成「运行中」。
        assert_eq!(
            infer_status(CLAUDE_IDLE_REDRAW_FRAME),
            SessionStatus::Active
        );
    }

    #[test]
    fn idle_session_without_hook_stays_idle_on_redraw() {
        // 刚恢复、还没跑过一轮的 Claude：daemon 里是 legacy Active（查询已降级为 Idle），
        // hook_updated_at 为 None。
        let status = Mutex::new(SessionStatus::Active);
        let hook = Mutex::new(None);
        let mut streak = IdleOutputStreak::default();
        let t0 = Instant::now();
        let actual = feed_pty_chunk(
            &status,
            &hook,
            &mut streak,
            CLAUDE_IDLE_REDRAW_FRAME,
            Duration::from_secs(600),
            false,
            t0,
        );
        assert_eq!(actual, SessionStatus::Idle);
        // 同一突发的后续 chunk（间隔很短）仍不算忙碌。
        let actual = feed_pty_chunk(
            &status,
            &hook,
            &mut streak,
            CLAUDE_IDLE_REDRAW_FRAME,
            Duration::from_millis(40),
            false,
            t0 + Duration::from_millis(40),
        );
        assert_eq!(actual, SessionStatus::Idle);
        assert!(!actual.is_busy());
    }

    #[test]
    fn idle_session_with_hook_stays_idle_on_redraw() {
        // 跑完过一轮：Stop hook 落 Idle 并写了时间戳（早已超过 30s 新鲜窗口）。
        let status = Mutex::new(SessionStatus::Idle);
        let t0 = Instant::now();
        let hook = Mutex::new(Some(t0));
        let mut streak = IdleOutputStreak::default();
        let now = t0 + Duration::from_secs(3600);
        let actual = feed_pty_chunk(
            &status,
            &hook,
            &mut streak,
            CLAUDE_IDLE_REDRAW_FRAME,
            Duration::from_secs(3600),
            false,
            now,
        );
        assert_eq!(actual, SessionStatus::Idle);
    }

    #[test]
    fn many_short_redraw_bursts_never_accumulate_into_busy() {
        // 多个面板轮流重绘：每段突发都很短，段间隔超过连续输出间隙，不能累计成「持续输出」。
        let status = Mutex::new(SessionStatus::Idle);
        let hook = Mutex::new(None);
        let mut streak = IdleOutputStreak::default();
        let t0 = Instant::now();
        for burst in 0..10u64 {
            let start = t0 + Duration::from_secs(burst * 2);
            for step in 0..5u64 {
                let actual = feed_pty_chunk(
                    &status,
                    &hook,
                    &mut streak,
                    CLAUDE_IDLE_REDRAW_FRAME,
                    Duration::from_millis(if step == 0 { 1800 } else { 50 }),
                    false,
                    start + Duration::from_millis(step * 50),
                );
                assert_eq!(actual, SessionStatus::Idle, "burst {burst} step {step}");
            }
        }
    }

    #[test]
    fn sustained_unsolicited_output_is_still_detected_as_busy() {
        // 无 hook、无输入，但连续输出超过释放阈值（shell 里跑起的 build）：照常识别为忙碌。
        let status = Mutex::new(SessionStatus::Idle);
        let hook = Mutex::new(None);
        let mut streak = IdleOutputStreak::default();
        let t0 = Instant::now();
        let mut last = SessionStatus::Idle;
        for step in 0..=50u64 {
            last = feed_pty_chunk(
                &status,
                &hook,
                &mut streak,
                "Compiling crate-x v0.1.0",
                Duration::from_millis(100),
                false,
                t0 + Duration::from_millis(step * 100),
            );
            if step < 40 {
                assert_eq!(last, SessionStatus::Idle, "step {step}");
            }
        }
        assert_eq!(last, SessionStatus::Active);
    }

    #[test]
    fn output_after_user_input_turns_busy_immediately() {
        // 无 hook 的 CLI：用户提交输入后的输出照旧立即推断为忙碌。
        let status = Mutex::new(SessionStatus::Active);
        let hook = Mutex::new(None);
        let mut streak = IdleOutputStreak::default();
        let actual = feed_pty_chunk(
            &status,
            &hook,
            &mut streak,
            "Working on it",
            Duration::from_secs(600),
            true,
            Instant::now(),
        );
        assert_eq!(actual, SessionStatus::Active);
    }

    #[test]
    fn unsolicited_gate_leaves_running_and_waiting_sessions_alone() {
        let mut streak = IdleOutputStreak::default();
        let now = Instant::now();
        // 正在输出的 legacy Active：继续输出保持忙碌。
        assert_eq!(
            gate_unsolicited_busy(
                SessionStatus::Active,
                SessionStatus::Active,
                Duration::from_millis(500),
                false,
                &mut streak,
                now,
            ),
            SessionStatus::Active
        );
        // 弱等待画面被重绘：保持等待，不被拉成 Idle 也不变忙碌。
        assert_eq!(
            gate_unsolicited_busy(
                SessionStatus::WaitingInput,
                SessionStatus::Active,
                Duration::from_secs(60),
                false,
                &mut streak,
                now,
            ),
            SessionStatus::WaitingInput
        );
        // 推断本身不是忙碌（提示符 / 审批）：原样放行。
        assert_eq!(
            gate_unsolicited_busy(
                SessionStatus::Idle,
                SessionStatus::WaitingInput,
                Duration::from_secs(60),
                false,
                &mut streak,
                now,
            ),
            SessionStatus::WaitingInput
        );
    }

    #[test]
    fn daemon_hook_status_survives_output_until_the_authority_window_expires() {
        let (service, _temp_dir) = terminal_service_for_test();
        install_recording_session(&service, "remote-hook", Arc::new(Mutex::new(Vec::new())));
        assert!(service.state_machine.lock().unwrap().is_none());
        service.apply_hook_status("remote-hook", SessionStatus::Thinking);
        let sessions = service.sessions.lock().unwrap();
        let session = sessions.get("remote-hook").unwrap();
        let received_at = session.hook_updated_at.lock().unwrap().unwrap();
        assert_eq!(
            update_pty_status(
                &session.status,
                &session.hook_updated_at,
                false,
                SessionStatus::Active,
                received_at + Duration::from_secs(29)
            ),
            (SessionStatus::Thinking, true),
        );
        // A missing follow-up hook must still permit the existing stale fallback.
        assert_eq!(
            update_pty_status(
                &session.status,
                &session.hook_updated_at,
                false,
                SessionStatus::Active,
                received_at + Duration::from_secs(31)
            ),
            (SessionStatus::Active, false),
        );
    }

    #[test]
    fn write_passes_control_bytes_through_unmodified() {
        // 回归：写入链路必须字节透明，Esc / Shift+Tab 不能被转义或规范化。
        // （容错 unescape 只在 MCP 边界做，见 orchestrator_service::decode_terminal_escapes）
        let (service, _temp_dir) = terminal_service_for_test();
        let writes = Arc::new(Mutex::new(Vec::new()));
        install_recording_session(&service, "session-1", writes.clone());

        for payload in ["\u{1b}", "\u{1b}[Z", "\u{3}", "\\x03"] {
            service.write("session-1", payload).expect("write");
        }

        let start = Instant::now();
        loop {
            let len = writes
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .len();
            if len == 4 {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "writer thread did not flush control bytes"
            );
            thread::sleep(Duration::from_millis(10));
        }

        let writes = writes
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        assert_eq!(writes, vec!["\u{1b}", "\u{1b}[Z", "\u{3}", "\\x03"]);
    }

    #[test]
    fn submit_to_session_serializes_text_and_enter_per_session() {
        let (service, _temp_dir) = terminal_service_for_test();
        let writes = Arc::new(Mutex::new(Vec::new()));
        install_recording_session(&service, "session-1", writes.clone());

        let first = {
            let service = service.clone();
            thread::spawn(move || service.submit_text_to_session("session-1", "alpha"))
        };
        let second = {
            let service = service.clone();
            thread::spawn(move || service.submit_text_to_session("session-1", "beta"))
        };

        first
            .join()
            .expect("first submit thread")
            .expect("first submit");
        second
            .join()
            .expect("second submit thread")
            .expect("second submit");

        let writes = writes
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        // fix(C2) review: 并发 submit 不能交错成 text/text/Enter/Enter。
        assert!(
            writes == vec!["alpha", "\r", "beta", "\r"]
                || writes == vec!["beta", "\r", "alpha", "\r"],
            "unexpected submit write order: {writes:?}"
        );
    }

    #[test]
    fn wrap_bracketed_paste_preserves_multiline_and_removes_embedded_end_markers() {
        assert_eq!(
            wrap_bracketed_paste("line 1\nline 2"),
            "\x1b[200~line 1\nline 2\x1b[201~"
        );
        assert_eq!(
            wrap_bracketed_paste("before\x1b[201~middle\x1b[201~after"),
            "\x1b[200~beforemiddleafter\x1b[201~"
        );
        let assembled_from_fragments = ["before", "\x1b[20", "1~after"].concat();
        assert_eq!(
            wrap_bracketed_paste(&assembled_from_fragments),
            "\x1b[200~beforeafter\x1b[201~"
        );
        assert_eq!(wrap_bracketed_paste(""), "\x1b[200~\x1b[201~");
        assert_eq!(wrap_bracketed_paste("\n"), "\x1b[200~\n\x1b[201~");
    }

    #[test]
    fn submit_delay_uses_ready_and_length_tiers() {
        assert_eq!(submit_delay_ms(64 * 1024, true), 200);
        assert_eq!(submit_delay_ms(64 * 1024, false), 4040);
        assert_eq!(submit_delay_ms(1024 * 1024, false), 5000);
    }

    #[test]
    fn submit_to_session_writes_multiline_paste_then_cr() {
        let (service, _temp_dir) = terminal_service_for_test();
        let writes = Arc::new(Mutex::new(Vec::new()));
        install_recording_session(&service, "session-multiline", writes.clone());
        set_recording_session_paste_ready(&service, "session-multiline");

        service
            .submit_text_to_session("session-multiline", "first\nsecond\nthird")
            .expect("submit multiline text");

        assert_eq!(
            writes
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_slice(),
            ["\x1b[200~first\nsecond\nthird\x1b[201~", "\r"]
        );
    }

    #[test]
    fn submit_to_session_writes_slash_command_then_cr() {
        let (service, _temp_dir) = terminal_service_for_test();
        let writes = Arc::new(Mutex::new(Vec::new()));
        install_recording_session(&service, "session-slash", writes.clone());
        set_recording_session_paste_ready(&service, "session-slash");

        service
            .submit_text_to_session("session-slash", "/clear")
            .expect("submit slash command");

        assert_eq!(
            writes
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_slice(),
            ["/clear", "\r"]
        );
    }

    #[test]
    fn write_waits_for_in_flight_submit_enter() {
        let (service, _temp_dir) = terminal_service_for_test();
        let writes = Arc::new(Mutex::new(Vec::new()));
        install_recording_session(&service, "session-1", writes.clone());
        set_recording_session_paste_ready(&service, "session-1");

        let submit = {
            let service = service.clone();
            thread::spawn(move || service.submit_text_to_session("session-1", "alpha"))
        };

        let start = Instant::now();
        loop {
            let has_text = writes
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_slice()
                == ["\x1b[200~alpha\x1b[201~"];
            if has_text {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "submit did not write initial text"
            );
            thread::sleep(Duration::from_millis(5));
        }

        service.write("session-1", "z").expect("keyboard write");
        submit
            .join()
            .expect("submit thread")
            .expect("submit should finish");

        let writes = writes
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        assert_eq!(writes, vec!["\x1b[200~alpha\x1b[201~", "\r", "z"]);
    }

    #[test]
    fn selected_shared_mcp_config_toml_for_codex_only_includes_allowed_servers() {
        let mut shared_mcp = SharedMcpConfig::default();
        shared_mcp.servers.insert(
            "fetch".to_string(),
            SharedMcpServerConfig {
                command: "uvx".to_string(),
                args: vec!["mcp-server-fetch".to_string()],
                env: HashMap::new(),
                shared: true,
                port: 3104,
                bridge_mode: BridgeMode::McpProxy,
                remote: None,
            },
        );
        shared_mcp.servers.insert(
            "Playwright".to_string(),
            SharedMcpServerConfig {
                command: "npx".to_string(),
                args: vec!["-y".to_string(), "@playwright/mcp@latest".to_string()],
                env: HashMap::new(),
                shared: true,
                port: 3101,
                bridge_mode: BridgeMode::McpProxy,
                remote: None,
            },
        );

        let config_toml =
            selected_shared_mcp_config_toml_for_codex(&["fetch".to_string()], &shared_mcp);
        let parsed = config_toml.parse::<toml::Value>().unwrap();
        let servers = parsed
            .get("mcp_servers")
            .and_then(toml::Value::as_table)
            .unwrap();

        assert_eq!(servers.len(), 1);
        assert_eq!(
            servers
                .get("fetch")
                .and_then(|server| server.get("command"))
                .and_then(toml::Value::as_str),
            Some("uvx")
        );
        assert!(!servers.contains_key("Playwright"));
    }

    // 强/弱分级：只有强判据（显式等待文案 / Y/n 确认）才弹通知；
    // `?` 结尾、裸 `>`、shell 提示符是弱判据——grok TUI 底栏常驻 `>`，
    // 每帧重绘翻边沿，弱判据弹通知就是通知洪水（2026-08 实测）。
    #[test]
    fn inferred_waiting_strength_strong_signals_notify() {
        assert!(inferred_waiting_is_strong("Continue? [Y/n]"));
        assert!(inferred_waiting_is_strong("Overwrite file? [y/N]"));
        assert!(inferred_waiting_is_strong("Waiting for input..."));
        assert!(inferred_waiting_is_strong(
            "This command needs your approval"
        ));
        // Codex approval overlays (issue #64-#4).
        assert!(inferred_waiting_is_strong(
            "Allow the ccpanes MCP server to run tool \"update_task_binding\"?\n› 1. Yes"
        ));
        assert!(inferred_waiting_is_strong(
            "Would you like to run the following command?\n$ rm -rf build"
        ));
    }

    #[test]
    fn inferred_waiting_strength_weak_signals_stay_silent() {
        // 这些仍会把状态徽章翻成 WaitingInput（infer_status 不变），但不打扰。
        assert!(!inferred_waiting_is_strong("需要补扫码吗?"));
        assert!(!inferred_waiting_is_strong(">"));
        assert!(!inferred_waiting_is_strong("PS>"));
        assert!(!inferred_waiting_is_strong("user@host $ "));
    }

    #[test]
    fn codex_waiting_status_ignores_weak_and_transient_strong_chunks() {
        let mut streak = 0;

        assert_eq!(
            stabilize_codex_waiting_status(
                CliTool::Codex,
                infer_status("Reviewing approval request?"),
                inferred_waiting_is_strong("Reviewing approval request?"),
                &mut streak,
            ),
            SessionStatus::Active
        );
        assert_eq!(streak, 0);

        assert_eq!(
            stabilize_codex_waiting_status(
                CliTool::Codex,
                infer_status("This command needs your approval"),
                inferred_waiting_is_strong("This command needs your approval"),
                &mut streak,
            ),
            SessionStatus::Active
        );
        assert_eq!(streak, 1);

        assert_eq!(
            stabilize_codex_waiting_status(
                CliTool::Codex,
                SessionStatus::Active,
                false,
                &mut streak,
            ),
            SessionStatus::Active
        );
        assert_eq!(streak, 0);
    }

    #[test]
    fn codex_waiting_status_requires_two_consecutive_strong_chunks() {
        let mut streak = 0;
        let prompt = "This command needs your approval";

        assert_eq!(
            stabilize_codex_waiting_status(
                CliTool::Codex,
                infer_status(prompt),
                inferred_waiting_is_strong(prompt),
                &mut streak,
            ),
            SessionStatus::Active
        );
        assert_eq!(
            stabilize_codex_waiting_status(
                CliTool::Codex,
                infer_status(prompt),
                inferred_waiting_is_strong(prompt),
                &mut streak,
            ),
            SessionStatus::WaitingInput
        );
    }

    #[test]
    fn non_codex_waiting_status_keeps_existing_single_chunk_behavior() {
        let mut streak = 0;
        assert_eq!(
            stabilize_codex_waiting_status(
                CliTool::Claude,
                SessionStatus::WaitingInput,
                true,
                &mut streak,
            ),
            SessionStatus::WaitingInput
        );
    }

    #[test]
    fn test_replay_buffer_tracks_alternate_screen_mode() {
        let mut replay = ReplayBuffer::new(1024);

        replay.push("hello");
        assert_eq!(replay.snapshot().buffer_mode, TerminalBufferMode::Normal);

        replay.push("\x1b[?1049h");
        assert_eq!(replay.snapshot().buffer_mode, TerminalBufferMode::Alternate);

        replay.push("\x1b[?1049l");
        assert_eq!(replay.snapshot().buffer_mode, TerminalBufferMode::Normal);
    }

    #[test]
    fn test_replay_buffer_trims_oldest_chunks_by_size() {
        let mut replay = ReplayBuffer::new(8);

        replay.push("1234");
        replay.push("5678");
        replay.push("90");

        let snapshot = replay.snapshot();
        assert_eq!(snapshot.data, "567890");
        assert_eq!(snapshot.buffer_mode, TerminalBufferMode::Normal);
    }

    // --- M3b-1: checkpoint 存储与 seq 记账 ---

    fn test_checkpoint(replay: &ReplayBuffer, anchor_seq: u64) -> TerminalCheckpoint {
        TerminalCheckpoint {
            checkpoint_epoch: replay.epoch,
            anchor_seq,
            snapshot_ansi: "PHOTO".to_string(),
            buffer_mode: TerminalBufferMode::Normal,
            cols: 80,
            rows: 24,
            checkpointed_at_ms: 0,
        }
    }

    #[test]
    fn checkpoint_store_accepts_valid_anchor() {
        let mut replay = ReplayBuffer::new(1024);
        replay.push("hello");
        replay.push("world");

        let outcome = replay.store_checkpoint(test_checkpoint(&replay, 5));
        assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 5 });

        let recovery = replay.recovery_snapshot();
        let cp = recovery.checkpoint.expect("stored checkpoint");
        assert_eq!(cp.anchor_seq, 5);
        assert_eq!(cp.snapshot_ansi, "PHOTO");
        assert_eq!(recovery.delta, "world");
        assert_eq!(recovery.end_seq, 10);
        assert_eq!(recovery.checkpoint_epoch, replay.epoch);
    }

    #[test]
    fn anchoring_trims_chunks_before_anchor_and_memory_shrinks() {
        // M3b-4：photo 接受后 anchor 之前的整段 chunk 被裁掉，内存不再随
        // 历史线性涨；照片经裁剪永不失效，恢复语义不变。
        let mut replay = ReplayBuffer::new(1024);
        replay.push("hello");
        replay.push("world");
        assert_eq!(replay.total_bytes, 10);

        let outcome = replay.store_checkpoint(test_checkpoint(&replay, 5));
        assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 5 });
        // "hello"（整段位于 anchor 之前）被裁；"world" 保留
        assert_eq!(replay.total_bytes, 5);
        assert_eq!(replay.window_start_seq, 5);

        let recovery = replay.recovery_snapshot();
        assert!(recovery.checkpoint.is_some());
        assert_eq!(recovery.delta, "world");
        // 旧端点：photo + 保留字节拼接串，画面完整
        assert_eq!(replay.snapshot().data, "PHOTOworld");
    }

    // --- B-4：查询序列在丢弃后能否经 desync 重放自愈（docs/71 §9.2）---

    #[test]
    fn recovery_delta_retains_query_sequences_the_emitter_dropped() {
        // 为什么这条能自愈：reader 线程先 replay.push()（terminal_service.rs:3588）
        // 再 batch_tx.send()（:3600），ReplayBuffer 完全不经过 emitter。所以 WS 有界
        // 队列整段跳过 / 前端 pendingBuffers 溢出丢掉的字节，**仍然在 ReplayBuffer
        // 里**——desync 后的 recovery delta 会把它们原样重放，前端 xterm 的
        // registerCsiHandler({final:"n"})（TerminalView.tsx:1110）随即补发 CPR，
        // 阻塞在 read 上的子进程得以解除。Orca 必须逐条丢弃路径打捞，是因为它的
        // keep-tail 丢弃层背后没有等价的 ReplayBuffer。
        let mut replay = ReplayBuffer::new(1024);
        replay.push("before");
        // 这一段假设已被 emitter 整段跳过（desync），前端从未见过
        replay.push("\x1b[6n");
        replay.push("after");

        let recovery = replay.recovery_snapshot();
        assert!(
            recovery.delta.contains("\x1b[6n"),
            "被丢弃的 CPR 查询必须留在 recovery delta 里，否则子进程永久阻塞"
        );
    }

    #[test]
    fn checkpoint_anchoring_never_trims_an_unanswered_query() {
        // 锚定裁剪（M3b-4）会丢掉 anchor 之前的整段 chunk，但不会丢掉“未被回答的
        // 查询”：前端只在 anchorCandidate() 非 null 时拍照，而它要求
        // received === written（terminalOutputSeqTracker.ts:109）——即 anchor 之前的
        // 每个字节都已写进 xterm、查询早已回过。所以被裁掉的查询必然是已回答的。
        let mut replay = ReplayBuffer::new(1024);
        replay.push("\x1b[6n"); // 已被前端解析并回复过
        replay.push("tail");
        let anchor = replay.pushed_seq - "tail".len() as u64;

        let outcome = replay.store_checkpoint(test_checkpoint(&replay, anchor));
        assert_eq!(
            outcome,
            StoreCheckpointOutcome::Accepted { anchor_seq: anchor }
        );
        // 查询被裁走了，但它对应的画面效果已烘进 photo，且回复早已送达
        assert_eq!(replay.recovery_snapshot().delta, "tail");
    }

    #[test]
    fn replay_eviction_is_the_only_path_that_loses_query_sequences() {
        // 残余挂起窗口：查询字节之后又产生了超过 LIVE_REPLAY_MAX_BYTES 的输出时，
        // evict_front（:814）把它挤出窗口 —— 这是全链路唯一让字节永久消失的地方。
        // 触发条件苛刻（发查询的程序此时正阻塞、产不出这些字节，需要第二个生产者），
        // 但不为零；若要加固，打捞逻辑只需挂在 evict_front 这一处，而非每条丢弃路径。
        let mut replay = ReplayBuffer::new(8);
        replay.push("\x1b[6n");
        replay.push("0123456789");

        let recovery = replay.recovery_snapshot();
        assert!(
            !recovery.delta.contains("\x1b[6n"),
            "本测试用于记录 evict 会丢查询这一事实；行为若变化需同步更新 docs/71 §9.2 B-4"
        );
    }

    #[test]
    fn anchoring_never_splits_chunks_across_anchor() {
        // anchor 落 chunk 边界（seq 按 chunk 累加）；跨界 chunk 整段保留
        // ——「丢弃只能整段」不变式。
        let mut replay = ReplayBuffer::new(1024);
        replay.push("abc");
        replay.push("defgh");
        // anchor = 3（第一段末尾）：裁 "abc" 留 "defgh"
        let outcome = replay.store_checkpoint(test_checkpoint(&replay, 3));
        assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 3 });
        assert_eq!(replay.recovery_snapshot().delta, "defgh");
        assert_eq!(replay.window_start_seq, 3);
    }

    #[test]
    fn checkpoint_store_rejects_epoch_mismatch() {
        let mut replay = ReplayBuffer::new(1024);
        replay.push("hello");

        let mut cp = test_checkpoint(&replay, 5);
        cp.checkpoint_epoch = replay.epoch.wrapping_add(1);
        assert_eq!(
            replay.store_checkpoint(cp),
            StoreCheckpointOutcome::RejectedEpochMismatch
        );
        assert!(replay.recovery_snapshot().checkpoint.is_none());
    }

    #[test]
    fn checkpoint_store_rejects_stale_anchor() {
        let mut replay = ReplayBuffer::new(1024);
        replay.push("hello");
        replay.push("world");
        assert_eq!(
            replay.store_checkpoint(test_checkpoint(&replay, 8)),
            StoreCheckpointOutcome::Accepted { anchor_seq: 8 }
        );

        // 等于现有锚点与小于现有锚点都算 stale。
        assert_eq!(
            replay.store_checkpoint(test_checkpoint(&replay, 8)),
            StoreCheckpointOutcome::RejectedStaleAnchor
        );
        assert_eq!(
            replay.store_checkpoint(test_checkpoint(&replay, 3)),
            StoreCheckpointOutcome::RejectedStaleAnchor
        );
    }

    #[test]
    fn checkpoint_store_rejects_anchor_gap_after_front_drop() {
        let mut replay = ReplayBuffer::new(8);
        replay.push("1234");
        replay.push("5678");
        replay.push("90");
        // front-drop 丢掉 "1234"，窗口起点推到 4。
        assert_eq!(replay.window_start_seq, 4);

        assert_eq!(
            replay.store_checkpoint(test_checkpoint(&replay, 2)),
            StoreCheckpointOutcome::RejectedAnchorGap
        );
    }

    #[test]
    fn checkpoint_store_rejects_future_anchor() {
        let mut replay = ReplayBuffer::new(1024);
        replay.push("hello");
        assert_eq!(
            replay.store_checkpoint(test_checkpoint(&replay, 6)),
            StoreCheckpointOutcome::RejectedFutureAnchor
        );
    }

    #[test]
    fn checkpoint_store_rejects_oversized_photo() {
        let mut replay = ReplayBuffer::new(1024);
        replay.push("hello");
        let mut cp = test_checkpoint(&replay, 5);
        cp.snapshot_ansi = "x".repeat(CHECKPOINT_SNAPSHOT_MAX_BYTES + 1);
        assert_eq!(
            replay.store_checkpoint(cp),
            StoreCheckpointOutcome::RejectedTooLarge
        );
    }

    #[test]
    fn recovery_snapshot_without_checkpoint_returns_full_window() {
        let mut replay = ReplayBuffer::new(8);
        replay.push("1234");
        replay.push("5678");
        replay.push("90");

        let recovery = replay.recovery_snapshot();
        assert!(recovery.checkpoint.is_none());
        assert_eq!(recovery.delta, "567890");
        assert_eq!(recovery.delta, replay.snapshot().data);
        assert_eq!(recovery.end_seq, 10);
        assert_eq!(recovery.buffer_mode, TerminalBufferMode::Normal);
    }

    #[test]
    fn recovery_snapshot_reports_delta_geometry_and_resize_offsets() {
        let mut replay = ReplayBuffer::new(1024);
        replay.record_geometry(80, 24);
        replay.push("ab");
        // UTF-16 offset：「中」1 码元、emoji 2 码元，与字节数不同。
        replay.push("中😀");
        replay.record_geometry(120, 30);
        replay.push("cd");
        replay.record_geometry(100, 30);

        let recovery = replay.recovery_snapshot();
        assert_eq!(recovery.delta, "ab中😀cd");
        assert_eq!(
            recovery.delta_geometry,
            Some(TerminalGeometry { cols: 80, rows: 24 })
        );
        assert_eq!(
            recovery.delta_resizes,
            vec![
                TerminalDeltaResize {
                    offset: 5,
                    cols: 120,
                    rows: 30
                },
                TerminalDeltaResize {
                    offset: 7,
                    cols: 100,
                    rows: 30
                },
            ]
        );
    }

    #[test]
    fn geometry_marks_follow_window_eviction_and_checkpoint_anchor() {
        let mut replay = ReplayBuffer::new(8);
        replay.record_geometry(80, 24);
        replay.push("1234");
        replay.record_geometry(90, 24);
        // 同 seq 连发只留最后一次；改回前一条尺寸时合并掉。
        replay.record_geometry(95, 24);
        replay.push("5678");
        replay.record_geometry(100, 40);
        replay.record_geometry(90, 24);
        replay.record_geometry(100, 40);
        replay.push("90");

        // 窗口前移到 4：起点尺寸取「≤ 4 的最后一条」= 95x24。
        let recovery = replay.recovery_snapshot();
        assert_eq!(recovery.delta, "567890");
        assert_eq!(
            recovery.delta_geometry,
            Some(TerminalGeometry { cols: 95, rows: 24 })
        );
        assert_eq!(
            recovery.delta_resizes,
            vec![TerminalDeltaResize {
                offset: 4,
                cols: 100,
                rows: 40
            }]
        );
        assert_eq!(replay.geometry_marks.len(), 2);

        // 照片锚在 8：delta 从 anchor 起算，起点尺寸 100x40，无窗口内 resize。
        assert_eq!(
            replay.store_checkpoint(test_checkpoint(&replay, 8)),
            StoreCheckpointOutcome::Accepted { anchor_seq: 8 }
        );
        let recovery = replay.recovery_snapshot();
        assert_eq!(recovery.delta, "90");
        assert_eq!(
            recovery.delta_geometry,
            Some(TerminalGeometry {
                cols: 100,
                rows: 40
            })
        );
        assert!(recovery.delta_resizes.is_empty());
    }

    #[test]
    fn checkpoint_invalidated_when_front_drop_passes_anchor() {
        let mut replay = ReplayBuffer::new(8);
        replay.push("abcd");
        assert_eq!(
            replay.store_checkpoint(test_checkpoint(&replay, 4)),
            StoreCheckpointOutcome::Accepted { anchor_seq: 4 }
        );

        // 窗口起点推到 4 == anchor：照片仍有效（delta 无缝）。
        replay.push("efgh");
        replay.push("ijkl");
        assert_eq!(replay.window_start_seq, 4);
        let recovery = replay.recovery_snapshot();
        assert!(recovery.checkpoint.is_some());
        assert_eq!(recovery.delta, "efghijkl");

        // 窗口起点推过 anchor：照片作废，回落纯窗口 delta。
        replay.push("mnop");
        assert_eq!(replay.window_start_seq, 8);
        let recovery = replay.recovery_snapshot();
        assert!(recovery.checkpoint.is_none());
        assert_eq!(recovery.delta, "ijklmnop");
    }

    #[test]
    fn checkpoint_invalidated_when_shrink_passes_anchor() {
        let mut replay = ReplayBuffer::new(1024);
        replay.push("abcd");
        replay.push("efgh");
        replay.push("ijkl");
        assert_eq!(
            replay.store_checkpoint(test_checkpoint(&replay, 4)),
            StoreCheckpointOutcome::Accepted { anchor_seq: 4 }
        );

        // dead 转移路径就是 shrink：先缩到 anchor 边界（仍有效）。
        replay.shrink(8);
        assert_eq!(replay.window_start_seq, 4);
        assert!(replay.recovery_snapshot().checkpoint.is_some());

        // 再缩推过 anchor：照片作废。
        replay.shrink(4);
        assert_eq!(replay.window_start_seq, 8);
        let recovery = replay.recovery_snapshot();
        assert!(recovery.checkpoint.is_none());
        assert_eq!(recovery.delta, "ijkl");
    }

    #[test]
    fn checkpoint_epochs_are_unique_across_buffers() {
        let first = ReplayBuffer::new(1024);
        let second = ReplayBuffer::new(1024);
        assert_ne!(first.epoch, second.epoch);
    }

    #[test]
    fn checkpoint_seeded_reassembly_matches_reference_stream() {
        // seeded table-driven 重组测试（评审修订 5：不引 proptest）。
        struct Lcg(u64);
        impl Lcg {
            fn next(&mut self) -> u64 {
                self.0 = self
                    .0
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                self.0 >> 33
            }
        }

        let mut rng = Lcg(0x5eed_2026);
        let mut replay = ReplayBuffer::new(16 * 1024);
        let mut reference = String::new();
        let mut anchor: Option<u64> = None;

        for round in 0..40 {
            let chunk_count = 1 + (rng.next() % 3) as usize;
            for _ in 0..chunk_count {
                // 偶发超大 chunk 触发 front-drop（可能推过锚点）。
                let len = if rng.next().is_multiple_of(7) {
                    8 * 1024 + (rng.next() % 4096) as usize
                } else {
                    1 + (rng.next() % 4096) as usize
                };
                let byte = b'a' + (rng.next() % 26) as u8;
                let chunk = String::from_utf8(vec![byte; len]).expect("ascii chunk");
                replay.push(&chunk);
                reference.push_str(&chunk);
            }

            // 随机时点拍照：anchor 取当时 pushed_seq（每轮至少 push 1 字节，
            // anchor 严格递增，必被接受）。
            if rng.next().is_multiple_of(3) {
                let anchor_seq = replay.pushed_seq;
                assert_eq!(
                    replay.store_checkpoint(test_checkpoint(&replay, anchor_seq)),
                    StoreCheckpointOutcome::Accepted { anchor_seq },
                    "round {round}: photo at pushed_seq must be accepted"
                );
                anchor = Some(anchor_seq);
            }

            // seq 记账不变式。
            assert_eq!(replay.pushed_seq, reference.len() as u64, "round {round}");
            assert_eq!(
                replay.pushed_seq - replay.window_start_seq,
                replay.total_bytes as u64,
                "round {round}: window accounting"
            );

            let window_start = replay.window_start_seq as usize;
            // M3b-4 锚定后旧端点语义 = photo + 保留字节拼接串（画面完整）；
            // 无有效照片时仍是纯窗口。
            let photo_prefix = replay
                .checkpoint
                .as_ref()
                .filter(|cp| cp.anchor_seq >= replay.window_start_seq)
                .map(|cp| cp.snapshot_ansi.as_str())
                .unwrap_or("");
            assert_eq!(
                replay.snapshot().data,
                format!("{photo_prefix}{}", &reference[window_start..]),
                "round {round}: legacy snapshot == photo + window suffix"
            );

            let recovery = replay.recovery_snapshot();
            assert_eq!(recovery.end_seq, replay.pushed_seq, "round {round}");
            match (&recovery.checkpoint, anchor) {
                (Some(cp), Some(anchor_seq)) => {
                    assert_eq!(cp.anchor_seq, anchor_seq, "round {round}");
                    assert_eq!(
                        recovery.delta,
                        &reference[anchor_seq as usize..],
                        "round {round}: photo + delta 重组必须等于参考全流后缀"
                    );
                }
                (None, stored) => {
                    if let Some(anchor_seq) = stored {
                        assert!(
                            anchor_seq < replay.window_start_seq,
                            "round {round}: valid photo must be returned"
                        );
                        // 照片被 front-drop 推过锚点后失效，后续轮次按无照片对待。
                        anchor = None;
                    }
                    assert_eq!(
                        recovery.delta,
                        &reference[window_start..],
                        "round {round}: fallback delta == window"
                    );
                }
                (Some(_), None) => {
                    panic!("round {round}: photo returned before any was stored")
                }
            }
        }
    }

    #[test]
    fn store_session_checkpoint_reaches_live_and_missing_sessions() {
        let (service, _temp_dir) = terminal_service_for_test();
        install_recording_session(&service, "session-cp", Arc::new(Mutex::new(Vec::new())));

        let epoch = {
            let sessions = service.sessions.lock().expect("sessions lock");
            let session = sessions.get("session-cp").expect("installed session");
            let mut replay = session.replay_buffer.lock().expect("replay lock");
            replay.push("hello");
            replay.epoch
        };

        let outcome = service
            .store_session_checkpoint(
                "session-cp",
                TerminalCheckpoint {
                    checkpoint_epoch: epoch,
                    anchor_seq: 5,
                    snapshot_ansi: "PHOTO".to_string(),
                    buffer_mode: TerminalBufferMode::Normal,
                    cols: 80,
                    rows: 24,
                    checkpointed_at_ms: 0,
                },
            )
            .expect("store on live session");
        assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 5 });

        let recovery = service
            .get_session_recovery_snapshot("session-cp")
            .expect("recovery query")
            .expect("live session snapshot");
        assert!(recovery.checkpoint.is_some());
        assert_eq!(recovery.delta, "");
        assert_eq!(recovery.end_seq, 5);

        // 会话不存在：store 报 NotFound，get 返回 None。
        let error = service
            .store_session_checkpoint(
                "missing",
                TerminalCheckpoint {
                    checkpoint_epoch: epoch,
                    anchor_seq: 0,
                    snapshot_ansi: String::new(),
                    buffer_mode: TerminalBufferMode::Normal,
                    cols: 80,
                    rows: 24,
                    checkpointed_at_ms: 0,
                },
            )
            .expect_err("missing session must error");
        assert_eq!(error.code(), Some("NOT_FOUND"));
        assert!(service
            .get_session_recovery_snapshot("missing")
            .expect("missing query")
            .is_none());
    }

    #[test]
    fn checkpoint_methods_reach_dead_buffers() {
        let (service, _temp_dir) = terminal_service_for_test();
        let replay_buffer = Arc::new(Mutex::new(ReplayBuffer::new(1024)));
        let epoch = {
            let mut replay = replay_buffer.lock().expect("replay lock");
            replay.push("bye");
            replay.epoch
        };
        service
            .dead_buffers
            .lock()
            .expect("dead_buffers lock")
            .insert(
                "session-dead".to_string(),
                DeadBufferEntry {
                    output_buffer: Arc::new(Mutex::new(OutputBuffer::new(10, 1024))),
                    replay_buffer,
                    created_at: Instant::now(),
                    exit_code: Arc::new(Mutex::new(Some(0))),
                    pid: None,
                    last_output_at: 0,
                },
            );

        let outcome = service
            .store_session_checkpoint(
                "session-dead",
                TerminalCheckpoint {
                    checkpoint_epoch: epoch,
                    anchor_seq: 3,
                    snapshot_ansi: "PHOTO".to_string(),
                    buffer_mode: TerminalBufferMode::Normal,
                    cols: 80,
                    rows: 24,
                    checkpointed_at_ms: 0,
                },
            )
            .expect("store on dead session");
        assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 3 });

        let recovery = service
            .get_session_recovery_snapshot("session-dead")
            .expect("recovery query")
            .expect("dead session snapshot");
        assert!(recovery.checkpoint.is_some());
        assert_eq!(recovery.delta, "");
        assert_eq!(recovery.end_seq, 3);
    }

    // --- M3b-2: 补拍扫描（needs_checkpoint / sessions_needing_checkpoint） ---

    #[test]
    fn needs_checkpoint_requires_valid_photo_and_threshold_excess() {
        let mut replay = ReplayBuffer::new(1024);
        replay.push("12345");

        // 无照片不催——首拍由前端边沿触发。
        assert!(!replay.needs_checkpoint(0));

        assert_eq!(
            replay.store_checkpoint(test_checkpoint(&replay, 5)),
            StoreCheckpointOutcome::Accepted { anchor_seq: 5 }
        );
        // 锚点即最新：无新增字节，不催。
        assert!(!replay.needs_checkpoint(0));

        replay.push("abc");
        // 差 3 字节：阈值 3 不催（严格大于），阈值 2 催。
        assert!(!replay.needs_checkpoint(3));
        assert!(replay.needs_checkpoint(2));
    }

    #[test]
    fn needs_checkpoint_false_after_window_pushes_past_anchor() {
        let mut replay = ReplayBuffer::new(8);
        replay.push("1234");
        assert_eq!(
            replay.store_checkpoint(test_checkpoint(&replay, 4)),
            StoreCheckpointOutcome::Accepted { anchor_seq: 4 }
        );
        // anchor == 窗口起点仍有效（delta 从锚点起完整保留），此时该催。
        replay.push("5678");
        replay.push("90ab");
        assert!(replay.needs_checkpoint(0));
        // front-drop 真正推过锚点 → 照片作废 → 回到"无照片不催"。
        replay.push("cdef");
        assert!(!replay.needs_checkpoint(0));
    }

    #[test]
    fn sessions_needing_checkpoint_scans_active_sessions_only() {
        let (service, _temp_dir) = terminal_service_for_test();
        install_recording_session(&service, "session-hot", Arc::new(Mutex::new(Vec::new())));
        install_recording_session(&service, "session-cold", Arc::new(Mutex::new(Vec::new())));

        {
            let sessions = service.sessions.lock().expect("sessions lock");
            let hot = sessions.get("session-hot").expect("hot session");
            let mut replay = hot.replay_buffer.lock().expect("replay lock");
            replay.push("base");
            let cp = test_checkpoint(&replay, 4);
            assert_eq!(
                replay.store_checkpoint(cp),
                StoreCheckpointOutcome::Accepted { anchor_seq: 4 }
            );
            replay.push("lots-of-new-bytes");
            // cold：有输出但没有照片 → 不该被催。
            let cold = sessions.get("session-cold").expect("cold session");
            cold.replay_buffer
                .lock()
                .expect("cold replay lock")
                .push("plenty of output without a photo");
        }

        assert_eq!(
            service.sessions_needing_checkpoint(8),
            vec!["session-hot".to_string()]
        );
        // 阈值大于差值：谁都不催。
        assert!(service.sessions_needing_checkpoint(1024).is_empty());
    }

    /// 阈值语义是**严格大于**，且该语义必须一路传到 service 层。
    ///
    /// ReplayBuffer 那层已有对照用例，但 service 是 daemon 周期扫描真正调的入口；
    /// 若这里的比较写成 `>=`，每轮扫描都会把"差值恰好等于阈值"的会话算进候选，
    /// 而重拍后差值归零、再涨回同一水位又被算进去——形成稳态的重复催拍。
    /// 前端每 60s（节流下限）被迫做一次全屏序列化，纯属白烧 CPU。
    #[test]
    fn sessions_needing_checkpoint_threshold_is_strictly_greater() {
        let (service, _temp_dir) = terminal_service_for_test();
        install_recording_session(&service, "session-1", Arc::new(Mutex::new(Vec::new())));

        {
            let sessions = service.sessions.lock().expect("sessions lock");
            let session = sessions.get("session-1").expect("session");
            let mut replay = session.replay_buffer.lock().expect("replay lock");
            replay.push("base");
            let cp = test_checkpoint(&replay, 4);
            assert_eq!(
                replay.store_checkpoint(cp),
                StoreCheckpointOutcome::Accepted { anchor_seq: 4 }
            );
            replay.push("abc"); // 锚点之后恰好 3 字节
        }

        assert!(
            service.sessions_needing_checkpoint(3).is_empty(),
            "差值 == 阈值不该催（严格大于）；写成 >= 会造成稳态重复催拍"
        );
        assert_eq!(
            service.sessions_needing_checkpoint(2),
            vec!["session-1".to_string()],
            "差值 > 阈值必须催"
        );
    }

    // --- strip_ansi_escapes 单元测试 ---

    #[test]
    fn test_strip_ansi_escapes() {
        let cases = [
            // 纯文本
            ("hello world", "hello world"),
            // ESC[38;5;14m (256色前景) + ">" + ESC[0m (重置)
            ("\x1b[38;5;14m>\x1b[0m", ">"),
            // Claude Code ink UI 实际输出的 ">" 提示符
            (
                "\x1b[?25l\x1b[2K\x1b[G\x1b[38;5;14m>\x1b[0m \x1b[?25h",
                "> ",
            ),
            // OSC 序列：ESC]0;title BEL
            ("\x1b]0;window title\x07some text", "some text"),
            // OSC 序列以 ST (ESC\) 终止
            ("\x1b]0;title\x1b\\text", "text"),
            // 混合
            (
                "\x1b[1mBold\x1b[0m \x1b[32mGreen\x1b[0m Normal",
                "Bold Green Normal",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(strip_ansi_escapes(input), expected, "input: {input:?}");
        }
    }

    // --- infer_status 增强测试 ---

    #[test]
    fn test_infer_status_waiting_input() {
        let cases = [
            // 显式 Y/n 确认
            "Continue? [Y/n]",
            // Claude Code ink UI 渲染的 ">" 提示符（含 ANSI 转义）
            "\x1b[?25l\x1b[2K\x1b[G\x1b[38;5;14m>\x1b[0m \x1b[?25h",
            // 剥离 ANSI 后只剩 ">"
            ">",
            "user@host:~$ ",
            "Do you want to continue?",
            // Cursor workspace trust
            "Workspace Trust\nTrust this workspace to enable agent tools?\n  [a] Trust",
            // Cursor run everything
            "Shell command needs approval\n  npm test\n  [y] Allow  [tab] allowlist  [shift+tab] Run Everything",
        ];
        for raw in cases {
            assert_eq!(
                infer_status(raw),
                SessionStatus::WaitingInput,
                "raw: {raw:?}"
            );
        }
    }

    #[test]
    fn test_infer_status_non_waiting() {
        let cases = [
            ("", SessionStatus::Active),
            ("Still working\nThinking...", SessionStatus::Thinking),
            (
                "Calling tool Shell\nrunning tool: Bash",
                SessionStatus::ToolRunning,
            ),
            // 普通工作输出不应被 Cursor chrome 短语误判
            (
                "compiling cursor module...\nrunning tests",
                SessionStatus::Active,
            ),
        ];
        for (raw, expected) in cases {
            assert_eq!(infer_status(raw), expected, "raw: {raw:?}");
        }
    }

    // --- strip_conpty_artifacts 单元测试 (不依赖 cfg(windows)) ---

    #[test]
    fn test_strip_conpty_artifacts() {
        let cat = |parts: &[&[u8]]| parts.concat();
        let cases: Vec<(&str, Vec<u8>, Vec<u8>)> = vec![
            // 模式 A: \x08 <char> \x1b[7m <space>
            // 实际场景: ConPTY 光标重绘 → 退格 + 重绘字符 '2' + 反显空格
            (
                "pattern A should be fully stripped",
                b"\x08\x32\x1b\x5b\x37\x6d\x20".to_vec(),
                vec![],
            ),
            // 有效数据 + 模式 A + 有效数据
            (
                "pattern A with surrounding data",
                cat(&[b"hello", b"\x08\x32\x1b\x5b\x37\x6d\x20", b"world"]),
                b"helloworld".to_vec(),
            ),
            // 模式 D: style-only 空闲帧
            (
                "pattern D (style-only) should be stripped",
                CONPTY_STYLE_ONLY.to_vec(),
                vec![],
            ),
            // 光标重绘: \x1b[27m + \x08 '2' \x1b[7m ' '
            // \x1b[27m 不再被剥离（它是合法的 SGR "关闭反显"），模式 A 仍会被剥离
            (
                "ESC[27m should pass through, only pattern A stripped",
                cat(&[b"\x1b\x5b\x32\x37\x6d", b"\x08\x32\x1b\x5b\x37\x6d\x20"]),
                b"\x1b[27m".to_vec(),
            ),
            (
                "normal data preserved",
                b"echo hello world\r\n".to_vec(),
                b"echo hello world\r\n".to_vec(),
            ),
            // ESC[21;6H + '2' + \x1b[7m + ' ' + style-only
            // \x1b[7m + ' ' 不再被剥离（合法 SGR 反显+空格），模式 D 仍会被剥离
            (
                "CSI with cursor style suffix",
                cat(&[b"\x1b[21;6H2", b"\x1b\x5b\x37\x6d\x20", CONPTY_STYLE_ONLY]),
                b"\x1b[21;6H2\x1b[7m ".to_vec(),
            ),
            // 多个伪影连续出现，\x1b[27m 透传，模式 A 剥离
            (
                "multiple artifacts in sequence",
                cat(&[
                    b"\x1b\x5b\x32\x37\x6d",
                    b"\x08\x61\x1b\x5b\x37\x6d\x20",
                    b"\x1b\x5b\x32\x37\x6d",
                    b"\x08\x62\x1b\x5b\x37\x6d\x20",
                ]),
                b"\x1b[27m\x1b[27m".to_vec(),
            ),
            // 合法反显序列不应被破坏：\x1b[7m text \x1b[27m
            // 这是 vim/less/htop 等 TUI 应用的标准用法
            (
                "legitimate reverse video sequences must pass through unchanged",
                b"\x1b[7m highlighted text \x1b[27m normal text".to_vec(),
                b"\x1b[7m highlighted text \x1b[27m normal text".to_vec(),
            ),
        ];
        for (label, input, expected) in cases {
            assert_eq!(strip_conpty_artifacts(&input), expected, "{label}");
        }
    }

    // --- trailing_partial_len 单元测试 ---

    #[test]
    fn test_trailing_partial_len() {
        let cases: [(&[u8], usize); 4] = [
            (b"hello", 0),
            // 末尾是 \x1b — 可能是模式 B/C/D 的开头
            (b"hello\x1b", 1),
            // 末尾 \x08 — 模式 A 的开头
            (b"hello\x08", 1),
            // 末尾 \x1b[39m — 模式 D 的前 5 字节
            (b"data\x1b\x5b\x33\x39\x6d", 5),
        ];
        for (input, expected) in cases {
            assert_eq!(trailing_partial_len(input), expected, "input: {input:?}");
        }
    }

    // --- UTF-8 安全处理测试 ---

    #[test]
    fn test_utf8_safe_complete_chunks() {
        let cases: [(&[u8], &str); 3] = [
            (b"hello", "hello"),
            ("你好".as_bytes(), "你好"),
            // GBK 输出解码
            (b"\xd6\xd0\xce\xc4 ABC", "中文 ABC"),
        ];
        for (input, expected) in cases {
            let mut carry = Vec::new();
            let result = utf8_safe_process(input, &mut carry);
            assert_eq!(result, Some(expected.to_string()));
            assert!(carry.is_empty());
        }
    }

    #[test]
    fn test_utf8_safe_split_chunks() {
        // UTF-8 多字节被拆开
        let mut carry = Vec::new();
        let full = "你".as_bytes(); // 3 bytes: E4 BD A0
                                    // 只发送前 2 字节
        let result1 = utf8_safe_process(&full[..2], &mut carry);
        assert_eq!(result1, None);
        assert_eq!(carry.len(), 2);
        // 发送剩余 1 字节
        let result2 = utf8_safe_process(&full[2..], &mut carry);
        assert_eq!(result2, Some("你".to_string()));
        assert!(carry.is_empty());

        // GBK 双字节被拆开
        let mut carry = Vec::new();
        let result1 = utf8_safe_process(b"\xd6", &mut carry);
        assert_eq!(result1, None);
        assert_eq!(carry, b"\xd6");
        let result2 = utf8_safe_process(b"\xd0\xce\xc4", &mut carry);
        assert_eq!(result2, Some("中文".to_string()));
        assert!(carry.is_empty());
    }

    // --- sanitize_windows_output 集成测试 (cfg(windows)) ---

    #[test]
    #[cfg(windows)]
    fn test_sanitize_strips_cursor_style() {
        // \x1b[7m + 空格 现在透传，模式 D 仍被剥离
        let mut state = WindowsOutputSanitizeState::default();
        let chunk = b"\x1b[21;6H2\x1b[7m \x1b[39m\x1b[49m\x1b[59m\x1b[0m\x1b[?25l";
        let output = sanitize_windows_output(chunk, &mut state, false);
        assert_eq!(output, b"\x1b[21;6H2\x1b[7m ");
    }

    #[test]
    #[cfg(windows)]
    fn test_sanitize_drops_style_noise() {
        let mut state = WindowsOutputSanitizeState::default();
        let output = sanitize_windows_output(CONPTY_STYLE_ONLY, &mut state, false);
        assert!(output.is_empty());
    }

    #[test]
    #[cfg(windows)]
    fn test_sanitize_disabled() {
        let mut state = WindowsOutputSanitizeState::default();
        let output = sanitize_windows_output(CONPTY_STYLE_ONLY, &mut state, true);
        assert_eq!(output, CONPTY_STYLE_ONLY);
    }

    #[test]
    #[cfg(windows)]
    fn test_sanitize_cross_chunk_artifacts() {
        let mut state = WindowsOutputSanitizeState::default();
        // 模式 D 被拆分到两个 chunk，\x1b[7m + 空格 现在透传
        let part1 = b"abc\x1b[7m \x1b[39m\x1b[49m";
        let part2 = b"\x1b[59m\x1b[0m\x1b[?25l";

        let out1 = sanitize_windows_output(part1, &mut state, false);
        let out2 = sanitize_windows_output(part2, &mut state, false);

        assert_eq!(out1, b"abc\x1b[7m ");
        assert!(out2.is_empty());
    }

    #[test]
    #[cfg(windows)]
    fn test_sanitize_cursor_redraw_with_variable_char() {
        // \x1b[27m 现在透传（合法 SGR），模式 A 仍被剥离
        let mut state = WindowsOutputSanitizeState::default();

        // 第一个 chunk: \x1b[27m — 透传
        let out = sanitize_windows_output(b"\x1b[27m", &mut state, false);
        assert_eq!(out, b"\x1b[27m");

        // 第二个 chunk: \x08 '2' \x1b[7m ' ' (模式 A) — 剥离
        let out = sanitize_windows_output(b"\x08\x32\x1b\x5b\x37\x6d\x20", &mut state, false);
        assert!(
            out.is_empty(),
            "cursor redraw with variable char '2' should be fully stripped"
        );
    }

    #[test]
    #[cfg(windows)]
    fn test_sanitize_repeated_cursor_redraw_no_leak() {
        // 模拟 ConPTY 对单次按键发送两轮光标重绘
        // \x1b[27m 透传，模式 A 剥离
        let mut state = WindowsOutputSanitizeState::default();

        // 第一轮
        let out = sanitize_windows_output(b"\x1b[27m", &mut state, false);
        assert_eq!(out, b"\x1b[27m");
        let out = sanitize_windows_output(b"\x08\x6b\x1b\x5b\x37\x6d\x20", &mut state, false);
        assert!(out.is_empty(), "first cursor redraw 'k' should be stripped");

        // 第二轮（重复）
        let out = sanitize_windows_output(b"\x1b[27m", &mut state, false);
        assert_eq!(out, b"\x1b[27m");
        let out = sanitize_windows_output(b"\x08\x6b\x1b\x5b\x37\x6d\x20", &mut state, false);
        assert!(
            out.is_empty(),
            "repeated cursor redraw 'k' should also be stripped"
        );
    }

    #[test]
    #[cfg(windows)]
    fn test_sanitize_real_data_with_valid_content() {
        // 有效 CSI 定位 + 字符 + \x1b[7m 空格（透传）+ 模式 D（剥离）
        let mut state = WindowsOutputSanitizeState::default();
        let mut chunk = Vec::new();
        chunk.extend_from_slice(b"\x1b[21;6H2"); // 有效：光标移动 + 字符 '2'
        chunk.extend_from_slice(b"\x1b\x5b\x37\x6d\x20"); // 合法 SGR 7 + 空格 — 透传
        chunk.extend_from_slice(CONPTY_STYLE_ONLY); // 模式 D — 剥离
        let output = sanitize_windows_output(&chunk, &mut state, false);
        assert_eq!(
            output, b"\x1b[21;6H2\x1b[7m ",
            "valid CSI + SGR preserved, only style-only frame stripped"
        );
    }

    // --- detect_shells 测试 ---

    #[test]
    fn test_detect_shells_not_empty() {
        let shells = detect_shells();
        assert!(!shells.is_empty(), "should detect at least one shell");
    }

    #[test]
    fn test_detects_ssh_password_prompt() {
        assert!(looks_like_ssh_password_prompt(
            "dev@devbox.local's password: "
        ));
        assert!(!looks_like_ssh_password_prompt(
            "Enter passphrase for key '/tmp/id_ed25519': "
        ));
        assert_eq!(ssh_password_response("secret"), b"secret\r");
    }

    #[test]
    fn temporary_ssh_password_is_available_to_terminal_auto_response() {
        let (service, _temp_dir) = terminal_service_for_test();
        service
            .ssh_credential_service
            .store_temporary_password("m1", "temporary-secret");
        let ssh = SshConnectionInfo {
            host: "example.com".to_string(),
            port: 22,
            user: Some("dev".to_string()),
            remote_path: "/root".to_string(),
            identity_file: None,
            machine_id: Some("m1".to_string()),
            auth_method: Some(crate::models::AuthMethod::Password),
        };

        let runtime = service
            .prepare_ssh_auth_runtime(Some(&ssh))
            .expect("prepare SSH auth")
            .expect("password runtime");
        assert_eq!(
            runtime.lock().expect("SSH auth runtime").saved_password,
            "temporary-secret"
        );
    }

    /// 分层原生配置的 Codex `-c` 叶子也随 SSH 远端命令带过去（逐个转义），其他 CLI 不带。
    #[test]
    fn ssh_remote_command_appends_native_codex_config_args() {
        let ssh = SshConnectionInfo {
            host: "example.com".to_string(),
            port: 22,
            user: Some("dev".to_string()),
            remote_path: "~".to_string(),
            identity_file: None,
            machine_id: None,
            auth_method: None,
        };
        let native = HashMap::from([(
            cc_cli_adapters::NATIVE_CODEX_CONFIG_OPTION.to_string(),
            serde_json::json!(["service_tier=\"fast\""]),
        )]);
        let (command, _) = ssh_remote_command(
            &ssh,
            CliTool::Codex,
            &HashMap::new(),
            None,
            false,
            &HashMap::new(),
            true,
            &native,
        );
        assert!(
            command.ends_with("'-c' 'service_tier=\"fast\"'"),
            "{command}"
        );
        let (claude, _) = ssh_remote_command(
            &ssh,
            CliTool::Claude,
            &HashMap::new(),
            None,
            false,
            &HashMap::new(),
            true,
            &native,
        );
        assert!(!claude.contains("service_tier"), "{claude}");
    }

    /// 引号里的 `~` 不会展开：`~/x` 要改写成 `$HOME`，否则远端报目录不存在。
    #[test]
    fn ssh_remote_command_enters_home_relative_directories() {
        let command = |cli_tool: CliTool, remote_path: &str| {
            let ssh = SshConnectionInfo {
                remote_path: remote_path.to_string(),
                ..ssh_home_target()
            };
            let none = HashMap::new();
            ssh_remote_command(
                &ssh,
                cli_tool,
                &none,
                None,
                false,
                &none,
                true,
                &HashMap::new(),
            )
            .0
        };
        for (path, expected) in [
            ("~/my app", "cd \"$HOME\"/'my app' && exec claude"),
            ("/srv/app", "cd '/srv/app' && exec claude"),
            ("~", "exec claude"),
        ] {
            assert_eq!(command(CliTool::Claude, path), expected);
        }
        // `~` 只能出现在 cd 里并被展开；作为参数传给 CLI 时是字面值，指不到目录。
        for cli_tool in CliTool::ALL {
            let line = command(*cli_tool, "~/my app");
            assert!(!line.contains('~'), "{cli_tool:?}: {line}");
        }
    }

    /// SSH 远端只导出五个非路径并行度键，`${K:-v}` 形式让远端 profile 已设的值优先；
    /// `RIPGREP_CONFIG_PATH` 是宿主路径，绝不能出现在远端命令里。
    #[test]
    fn ssh_remote_command_exports_portable_perf_env_only_when_unset() {
        let ssh = SshConnectionInfo {
            host: "example.com".to_string(),
            port: 22,
            user: Some("dev".to_string()),
            remote_path: "/srv/app".to_string(),
            identity_file: None,
            machine_id: None,
            auth_method: None,
        };
        let plan = crate::utils::perf_env::plan_perf_env(
            &crate::models::settings::PerformanceSettings::default(),
            32,
            Some(PathBuf::from(r"C:\data\runtime\rgrc")),
        );
        let mut session_env = HashMap::new();
        crate::utils::perf_env::apply_perf_env_with(&mut session_env, &plan, |_| false);

        let (command, _) = ssh_remote_command(
            &ssh,
            CliTool::Claude,
            &HashMap::new(),
            None,
            false,
            &session_env,
            true,
            &HashMap::new(),
        );

        assert!(
            command.contains("export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-'24'}"),
            "{command}"
        );
        assert!(
            command.contains("export MAKEFLAGS=${MAKEFLAGS:-'-j24'}"),
            "{command}"
        );
        assert!(!command.contains("RIPGREP_CONFIG_PATH"), "{command}");
        assert!(command.contains("cd '/srv/app'"), "{command}");
        assert!(command.ends_with("exec claude"), "{command}");

        let (plain, _) = ssh_remote_command(
            &ssh,
            CliTool::Claude,
            &HashMap::new(),
            None,
            false,
            &HashMap::new(),
            true,
            &HashMap::new(),
        );
        assert!(!plain.contains("CARGO_BUILD_JOBS"), "{plain}");
    }

    /// 应用内 SSH2 通道：供应商凭证一个字都不进远端命令行，全部交给带外环境文件；
    /// CLI 用 exec 替换 shell，会话期间进程表里不留这条命令。
    #[test]
    fn ssh_remote_command_keeps_provider_secrets_out_of_argv() {
        let ssh = SshConnectionInfo {
            host: "example.com".to_string(),
            port: 22,
            user: Some("dev".to_string()),
            remote_path: "/srv/app".to_string(),
            identity_file: None,
            machine_id: None,
            auth_method: None,
        };
        let provider_env = HashMap::from([
            (
                "ANTHROPIC_AUTH_TOKEN".to_string(),
                "sk-test-secret".to_string(),
            ),
            (
                "ANTHROPIC_BASE_URL".to_string(),
                "https://relay.example".to_string(),
            ),
        ]);

        let (command, secrets) = ssh_remote_command(
            &ssh,
            CliTool::Claude,
            &provider_env,
            None,
            false,
            &HashMap::new(),
            true,
            &HashMap::new(),
        );
        assert!(!command.contains("sk-test-secret"), "{command}");
        assert!(!command.contains("ANTHROPIC_AUTH_TOKEN"), "{command}");
        assert!(command.ends_with("exec claude"), "{command}");
        assert_eq!(
            secrets,
            vec![
                (
                    "ANTHROPIC_AUTH_TOKEN".to_string(),
                    "sk-test-secret".to_string()
                ),
                (
                    "ANTHROPIC_BASE_URL".to_string(),
                    "https://relay.example".to_string()
                ),
            ]
        );

        // 系统 ssh 回退没有第二条通道：只能内联（托管供应商在该路径已被 create_session 拒绝）
        let (inline, none) = ssh_remote_command(
            &ssh,
            CliTool::Claude,
            &provider_env,
            None,
            false,
            &HashMap::new(),
            false,
            &HashMap::new(),
        );
        assert!(none.is_empty());
        assert!(inline.contains("export ANTHROPIC_BASE_URL="), "{inline}");

        // 纯 shell 会话本身就是 exec，不能叠成 `exec exec`
        let (shell, _) = ssh_remote_command(
            &ssh,
            CliTool::None,
            &HashMap::new(),
            None,
            false,
            &HashMap::new(),
            true,
            &HashMap::new(),
        );
        assert!(shell.ends_with("exec $SHELL -l"), "{shell}");
        assert!(!shell.contains("exec exec"), "{shell}");
    }

    #[test]
    fn test_normalize_prompt_text_strips_ansi() {
        assert_eq!(
            normalize_prompt_text("\x1b[31mPassword:\x1b[0m\r"),
            "Password:\n"
        );
    }

    #[test]
    fn test_ssh_session_options_include_keepalive_and_timeout() {
        let mut args = vec!["-tt".to_string()];
        append_ssh_session_options(&mut args);

        assert!(args
            .windows(2)
            .any(|pair| pair[0] == "-o" && pair[1] == "ConnectTimeout=10"));
        assert!(args
            .windows(2)
            .any(|pair| pair[0] == "-o" && pair[1] == "ServerAliveInterval=15"));
        assert!(args
            .windows(2)
            .any(|pair| pair[0] == "-o" && pair[1] == "ServerAliveCountMax=2"));
        assert!(args
            .windows(2)
            .any(|pair| pair[0] == "-o" && pair[1] == "TCPKeepAlive=yes"));
    }
}
