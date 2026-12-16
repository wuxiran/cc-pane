//! Oh My Pi (`omp`) CLI adapter.
//!
//! Oh My Pi is a fork of Pi with an identical command-line surface: the same
//! `--provider`/`--model`/`--session`/`--thinking` flags, the same
//! `PI_CODING_AGENT_DIR` environment contract, and the same JSONL session
//! format. Differences that matter for launches: state lives under `~/.omp`
//! instead of `~/.pi`, and there are no `--name` or project-trust flags. The
//! shared Pi-family launch core in [`crate::pi`] owns the details; this module
//! only declares the Oh My Pi surface and capabilities.
//!
//! MCP（docs/104）：与上游 Pi 不同，omp **原生支持 MCP**（stdio/HTTP/SSE，
//! `@oh-my-pi/pi-coding-agent` ≥17 实机取证：`src/config/mcp-schema.json`，
//! 与 Claude 同形 `{"mcpServers":{...}}`）。没有 per-launch flag，注入面是
//! 它原生读取的项目级 `.omp/mcp.json`（`mcp.enableProjectConfig` 默认 true），
//! 由 [`crate::mcp_file_injection`] 收据驱动同步，用户自有条目永不覆盖。
//! 隔离模式（disable_unlisted）v1 不支持：omp 还会从 .claude/.cursor 等
//! 外部配置导入 server，没有逐源禁用通道，与 grok 同款 warn 降级。

use crate::descriptor::{
    CliDescriptor, EndpointPreference, InstallDescriptor, InstallMethod, ProviderEnvDescriptor,
    ANY_OS, GEMINI_API_BASE, SCRIPT, UNIX, WINDOWS,
};
use crate::launch_args::{build_launch_args, LaunchArgs, LaunchArgsInput};
use crate::pi::{PiFamilyAdapter, OMP_FAMILY_CONFIG, PI_FAMILY_CONFLICT_VARS};
use crate::{
    CliAdapterContext, CliCommandResult, CliToolAdapter, CliToolCapabilities, CliToolInfo,
    SkillDeliveryMode,
};
use anyhow::Result;
use std::path::{Path, PathBuf};

/// 静态知识（docs/124 descriptor 组）。
pub(crate) const DESCRIPTOR: CliDescriptor = CliDescriptor {
    id: "omp",
    display_name: "Oh My Pi",
    product_name: "Oh My Pi",
    short_name: "Oh My Pi",
    executable: "omp",
    always_auto_approves: false,
    home: None,
    install: InstallDescriptor {
        homepage: Some("https://omp.sh/docs/quickstart"),
        methods: &[
            InstallMethod::new(
                SCRIPT,
                "curl -fsSL https://omp.sh/install | sh",
                UNIX,
                Some("curl"),
            ),
            InstallMethod::new(
                SCRIPT,
                "irm https://omp.sh/install.ps1 | iex",
                WINDOWS,
                None,
            ),
            InstallMethod::new(
                "Homebrew",
                "brew install can1357/tap/omp",
                UNIX,
                Some("brew"),
            ),
            InstallMethod::new(
                "Bun",
                "bun install -g @oh-my-pi/pi-coding-agent",
                ANY_OS,
                Some("bun"),
            ),
        ],
        npm_package: Some("@oh-my-pi/pi-coding-agent"),
        pypi_package: None,
        self_update: None,
        wsl: None,
        missing_hint: Some(
            "Install Oh My Pi with: irm https://omp.sh/install.ps1 | iex (Bun >= 1.3.14 required)",
        ),
    },
    provider_env: ProviderEnvDescriptor {
        conflict_vars: PI_FAMILY_CONFLICT_VARS,
        telemetry_opt_out: &[],
        endpoint: EndpointPreference::ProviderPrimary,
        gemini_base_url_var: GEMINI_API_BASE,
    },
    acp: None,
};

pub struct OmpAdapter {
    family: PiFamilyAdapter,
}

impl OmpAdapter {
    pub fn new() -> Self {
        Self {
            family: PiFamilyAdapter::new(
                OMP_FAMILY_CONFIG,
                DESCRIPTOR.tool_info(),
                omp_capabilities(),
            ),
        }
    }
}

impl Default for OmpAdapter {
    fn default() -> Self {
        Self::new()
    }
}

/// Oh My Pi's RPC transport exists upstream, but CC-Panes' structured RPC
/// service is wired to Pi only. Structured-result reporting therefore stays
/// off until the RPC service learns the omp executable.
fn omp_capabilities() -> CliToolCapabilities {
    CliToolCapabilities {
        supports_provider: true,
        supports_resume: true,
        // omp 原生读项目 .omp/mcp.json（stdio/HTTP/SSE 全支持），启动期同步注入
        supports_mcp: true,
        supports_system_prompt: true,
        supports_workspace: false,
        supports_project_hooks: false,
        supports_issued_session_id: false,
        supports_rpc: false,
        supports_structured_result: false,
        // omp 有 tools.approvalMode；`--yolo` 强制本进程 yolo（omp.sh/docs/approvals）
        supports_yolo: true,
        supports_orchestrated_launch: false,
        supports_effort_option: false,
        supports_verbose_option: false,
        supports_max_turns_option: false,
        compatible_provider_types: crate::pi::pi_family_compatible_provider_types(),
    }
}

impl OmpAdapter {
    /// 比 Pi 多认一个 `PI_CONFIG_DIR`：替换 `~/.omp` 的目录名，优先级低于 `PI_CODING_AGENT_DIR`
    /// （can1357/oh-my-pi docs/environment-variables.md）。
    fn user_agent_dir(&self) -> Option<PathBuf> {
        match crate::discovery::env_dir("PI_CONFIG_DIR") {
            Some(name) if std::env::var_os("PI_CODING_AGENT_DIR").is_none_or(|v| v.is_empty()) => {
                dirs::home_dir().map(|home| home.join(name).join("agent"))
            }
            _ => self.family.user_agent_dir(),
        }
    }
}

impl CliToolAdapter for OmpAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        self.family.info()
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        self.family.capabilities()
    }

    /// `<agent 目录>/skills`（默认 `~/.omp/agent/skills`）。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        self.user_agent_dir().map(|dir| dir.join("skills"))
    }

    fn project_skill_roots(&self) -> &'static [&'static str] {
        &[".agents/skills", ".claude/skills", ".omp/skills"]
    }

    /// 默认 profile 的 `<agent 目录>/mcp.json`，兼容的 `.mcp.json` 优先级更低
    /// （can1357/oh-my-pi docs/mcp-config.md；具名 profile 不读；本机未装，未实机）。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        let dir = self.user_agent_dir()?;
        Some(crate::discovery::UserMcpConfig::new(
            vec![dir.join(".mcp.json"), dir.join("mcp.json")],
            crate::discovery::parse_claude_shape,
        ))
    }

    /// 没有启动时的上报通道，由会话索引按目录 + 时间对账。
    fn resume_id_strategy(&self) -> crate::ResumeIdStrategy {
        crate::ResumeIdStrategy::SessionIndex {
            runtimes: crate::ResumeIdRuntimes::LOCAL_AND_WSL,
        }
    }

    /// docs/110 批 0：当前代码的真实注入面（不是目标形态），守卫见 tests/injection_profile_honesty.rs。
    /// - MCP：项目级 `.omp/mcp.json`（收据驱动），同项目会话共享；ccpanes 与远程请求头用 `${VAR}`
    ///   占位符，各会话展开成自己的值（docs/110 批 2）；隔离只 warn。
    /// - 技能：挂载根经 `--plugin-dir`（Claude 插件布局）；`--append-system-prompt` 是提示词通道。
    ///   WSL 不注入；SSH 启动被拒。
    fn injection_profile(&self) -> crate::InjectionProfile {
        use crate::injection_profile::*;
        InjectionProfile {
            mcp: project_file_mcp(false, true, vec![]),
            skills: SkillsInjection {
                mount: SkillMount::PluginDir,
                prompt_fallback: true,
                native_sources: vec![],
            },
            runtimes: InjectionRuntimes {
                wsl: RuntimeInjection::launch_only(),
                ssh: RuntimeInjection::unavailable(),
            },
        }
    }

    /// Oh My Pi reads Agent Skills from `~/.omp/agent/skills` using the same
    /// SKILL.md layout as Pi, so the Pi skill bundle is directly compatible.
    fn global_skills_dir(&self) -> Option<PathBuf> {
        self.family.global_skills_dir()
    }

    fn skill_delivery_modes(&self) -> Vec<SkillDeliveryMode> {
        vec![SkillDeliveryMode::PiSkill]
    }

    fn can_report_task_result(&self) -> bool {
        self.family.capabilities().supports_structured_result
    }

    fn launch_args(&self, input: &LaunchArgsInput<'_>) -> Result<LaunchArgs> {
        self.family.launch_args(input)
    }

    fn build_command(&self, ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        // MCP 注入（docs/104 → docs/110 批 2）：omp 启动时原生读取 <项目>/.omp/mcp.json，并在
        // 发现期展开 `${VAR}`（omp docs/mcp-config.md）。ccpanes 的端口 / token / launchId 与远程
        // 请求头都写成占位符，真实值走本会话环境变量：项目文件被同项目所有会话共享，也各带各的身份。
        let mcp = crate::project_mcp::sync_for_launch(
            ctx,
            &crate::project_mcp_dialects::OMP,
            &crate::project_mcp::ccpanes_http(ctx),
        );
        let launch = build_launch_args(self, &ctx.session_id, &self.family.local_input(ctx))?;
        let mut result = self.family.finish_local_command(ctx, launch)?;
        result.env_inject.extend(mcp.env);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi::{
        cleanup_omp_managed_state, pi_managed_state_key, PiAdapterOptions, PI_CODING_AGENT_DIR_ENV,
        PI_CODING_AGENT_SESSION_DIR_ENV, PI_MANAGED_STATE_DIR_NAME, PI_NATIVE_PROVIDER_OPTION,
        PI_SESSION_NAME_OPTION, PI_TRANSPORT_OPTION,
    };
    use crate::CliProvider;
    use serde_json::json;
    use std::collections::{BTreeMap, HashMap};
    use std::path::PathBuf;

    fn context(managed_provider: Option<CliProvider>) -> CliAdapterContext {
        CliAdapterContext {
            session_id: "pane-session".to_string(),
            project_path: "/repo".to_string(),
            workspace_path: None,
            provider: managed_provider,
            executable_override: Some("omp-test".to_string()),
            adapter_options: HashMap::new(),
            resume_id: None,
            issued_session_id: None,
            skip_mcp: false,
            skip_ccpanes_mcp: false,
            yolo_mode: false,
            append_system_prompt: None,
            initial_prompt: None,
            orchestrator_port: None,
            orchestrator_token: None,
            launch_id: None,
            data_dir: std::env::temp_dir(),
            shared_mcp_urls: HashMap::new(),
            shared_mcp_stdio: Default::default(),
            shared_mcp_remote: Default::default(),
            hub_covered_mcp_servers: Vec::new(),
            allowed_mcp_server_ids: Vec::new(),
            disable_unlisted_mcp_servers: false,
            skill_mount_paths: Vec::new(),
            workspace_mcp_servers: Default::default(),
        }
    }

    fn provider(provider_type: &str) -> CliProvider {
        CliProvider {
            id: "managed-provider".to_string(),
            name: "Managed Provider".to_string(),
            provider_type: provider_type.to_string(),
            api_key: Some("managed-secret".to_string()),
            base_url: None,
            region: None,
            project_id: None,
            aws_profile: None,
            config_dir: None,
            codex_wire_api: None,
            is_default: false,
            disable_telemetry: false,
        }
    }

    #[test]
    fn yolo_mode_forces_omp_yolo_approval() {
        let mut ctx = context(None);
        let result = OmpAdapter::new().build_command(&ctx).unwrap();
        assert!(!result.args.iter().any(|arg| arg == "--yolo"));
        ctx.yolo_mode = true;
        let result = OmpAdapter::new().build_command(&ctx).unwrap();
        assert!(result.args.iter().any(|arg| arg == "--yolo"));
    }

    #[test]
    fn native_command_omits_pi_only_flags_and_ignores_stale_pi_options() {
        let mut ctx = context(None);
        // Launch profiles shared across tools can carry leftover Pi keys; omp
        // must not consume or reject them.
        ctx.adapter_options = HashMap::from([
            (PI_TRANSPORT_OPTION.to_string(), json!("rpc")),
            (PI_NATIVE_PROVIDER_OPTION.to_string(), json!("openai-codex")),
            (PI_SESSION_NAME_OPTION.to_string(), json!("Research")),
            ("effort".to_string(), json!("xhigh")),
            ("extraArgs".to_string(), json!(["--flag"])),
        ]);
        ctx.resume_id = Some("omp-session-id".to_string());
        ctx.append_system_prompt = Some("Follow the repository instructions".to_string());
        ctx.initial_prompt = Some("Inspect the issue".to_string());

        let result = OmpAdapter::new().build_command(&ctx).unwrap();
        assert_eq!(result.command, "omp-test");
        assert_eq!(
            result.args,
            vec![
                "--thinking",
                "xhigh",
                "--append-system-prompt",
                "Follow the repository instructions",
                "--session",
                "omp-session-id",
                "--flag",
                "Inspect the issue",
            ]
        );
        assert!(result.env_inject.is_empty());
        assert!(result.env_remove.is_empty());
    }

    #[test]
    fn managed_provider_uses_omp_state_dirs_and_environment_credentials() {
        let mut ctx = context(Some(provider("anthropic")));
        ctx.adapter_options
            .insert("__ccpanesModelId".to_string(), json!("claude-sonnet-4"));
        ctx.initial_prompt = Some("Review this change".to_string());

        let result = OmpAdapter::new().build_command(&ctx).unwrap();
        assert_eq!(
            result.args,
            vec![
                "--provider",
                "anthropic",
                "--model",
                "claude-sonnet-4",
                "Review this change"
            ]
        );
        assert_eq!(
            result
                .env_inject
                .get("ANTHROPIC_API_KEY")
                .map(String::as_str),
            Some("managed-secret")
        );
        let state_dir = result
            .env_inject
            .get(PI_CODING_AGENT_DIR_ENV)
            .expect("managed omp state directory");
        let expected_state_dir = ctx
            .data_dir
            .join("omp-managed")
            .join("runs")
            .join(pi_managed_state_key(&ctx.session_id));
        assert_eq!(PathBuf::from(state_dir), expected_state_dir);
        assert!(PathBuf::from(state_dir).starts_with(ctx.data_dir.join("omp-managed")));
        assert!(result
            .env_inject
            .get(PI_CODING_AGENT_SESSION_DIR_ENV)
            .is_some_and(
                |path| path.ends_with(".omp\\agent\\sessions\\ccpanes-managed")
                    || path.ends_with(".omp/agent/sessions/ccpanes-managed")
            ));
        assert!(!result.args.iter().any(|arg| arg.contains("managed-secret")));
    }

    #[test]
    fn omp_state_cleanup_is_isolated_from_pi_state() {
        let data_dir = std::env::temp_dir();
        let session_id = format!("omp-cleanup-{}", std::process::id());
        let omp_dir = data_dir
            .join("omp-managed")
            .join("runs")
            .join(pi_managed_state_key(&session_id));
        let pi_dir = data_dir
            .join(PI_MANAGED_STATE_DIR_NAME)
            .join("runs")
            .join(pi_managed_state_key(&session_id));
        std::fs::create_dir_all(&omp_dir).expect("create omp state dir");
        std::fs::create_dir_all(&pi_dir).expect("create pi state dir");
        std::fs::write(omp_dir.join("state.json"), "test").expect("seed omp state");

        cleanup_omp_managed_state(&data_dir, &session_id).expect("cleanup omp state");

        assert!(!omp_dir.exists());
        assert!(pi_dir.exists(), "omp cleanup must not touch pi state");
        std::fs::remove_dir_all(&pi_dir).ok();
    }

    #[test]
    fn omp_capabilities_match_current_integration_surface() {
        let adapter = OmpAdapter::new();
        let info = adapter.info();
        assert_eq!(info.id, "omp");
        assert_eq!(info.executable, "omp");
        let caps = adapter.capabilities();
        assert!(!caps.supports_rpc);
        assert!(!caps.supports_structured_result);
        assert!(!adapter.can_report_task_result());
        assert!(
            caps.supports_mcp,
            "omp natively reads .omp/mcp.json (docs/104)"
        );
        assert!(caps.supports_yolo);
        assert!(!caps.supports_orchestrated_launch);
        assert!(!caps.supports_effort_option);
        assert!(!caps.supports_verbose_option);
        assert!(!caps.supports_max_turns_option);
        assert_eq!(
            adapter.skill_delivery_modes(),
            vec![SkillDeliveryMode::PiSkill]
        );
        assert_eq!(
            adapter.global_skills_dir(),
            dirs::home_dir().map(|home| home.join(".omp").join("agent").join("skills"))
        );
    }

    #[test]
    fn pi_only_options_do_not_surface_in_omp_errors() {
        // Invalid Pi-specific values must be ignored rather than rejected,
        // because omp never consumes those option keys.
        let mut ctx = context(None);
        ctx.adapter_options
            .insert(PI_TRANSPORT_OPTION.to_string(), json!("invalid-transport"));
        assert!(OmpAdapter::new().build_command(&ctx).is_ok());
        assert!(
            PiAdapterOptions::from_adapter_options(&ctx.adapter_options).is_err(),
            "the same payload must still be invalid for the Pi adapter"
        );
    }

    #[test]
    fn mcp_sync_writes_project_omp_config() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = context(None);
        ctx.data_dir = dir.path().join("isolated-data");
        ctx.project_path = dir.path().to_string_lossy().into_owned();
        ctx.orchestrator_port = Some(3100);
        ctx.orchestrator_token = Some("tok".to_string());
        ctx.workspace_mcp_servers = BTreeMap::from([
            (
                "layer-stdio".to_string(),
                json!({"command":"npx","args":["-y","ctx7"],"env":{}}),
            ),
            (
                "layer-http".to_string(),
                json!({"type":"http","url":"https://remote/mcp"}),
            ),
        ]);
        ctx.shared_mcp_urls = HashMap::from([(
            "shared1".to_string(),
            "http://127.0.0.1:3101/mcp".to_string(),
        )]);

        ctx.launch_id = Some("launch-omp-1".to_string());
        let result = OmpAdapter::new().build_command(&ctx).unwrap();

        let target = dir.path().join(".omp").join("mcp.json");
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
        // 层条目 stdio + http 原样进（omp 全支持）
        assert_eq!(value["mcpServers"]["layer-stdio"]["command"], "npx");
        assert_eq!(
            value["mcpServers"]["layer-http"]["url"],
            "https://remote/mcp"
        );
        // 共享 MCP 走 HTTP 桥 URL
        assert_eq!(value["mcpServers"]["shared1"]["type"], "http");
        // ccpanes 内置（docs/110 批 2）：HTTP + Authorization，端口 / token / launchId 全是
        // `${VAR}` 占位符，文件里没有秘密；真实值走本会话环境变量
        assert_eq!(
            value["mcpServers"]["ccpanes"]["url"],
            "http://127.0.0.1:${CC_PANES_API_PORT}/mcp?launchId=${CC_PANES_LAUNCH_ID}"
        );
        assert_eq!(
            value["mcpServers"]["ccpanes"]["headers"]["Authorization"],
            "Bearer ${CC_PANES_API_TOKEN}"
        );
        assert!(!std::fs::read_to_string(&target).unwrap().contains("tok\""));
        assert_eq!(result.env_inject["CC_PANES_API_TOKEN"], "tok");
        assert_eq!(result.env_inject["CC_PANES_API_PORT"], "3100");
        assert_eq!(result.env_inject["CC_PANES_LAUNCH_ID"], "launch-omp-1");
        // token 守卫：.omp/.gitignore 覆盖 mcp.json
        let guard = std::fs::read_to_string(dir.path().join(".omp").join(".gitignore")).unwrap();
        assert!(guard.contains("mcp.json"));
    }

    #[test]
    fn skip_mcp_removes_previously_injected_entries() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = context(None);
        ctx.data_dir = dir.path().join("isolated-data");
        ctx.project_path = dir.path().to_string_lossy().into_owned();
        ctx.workspace_mcp_servers =
            BTreeMap::from([("ctx7".to_string(), json!({"command":"npx"}))]);
        OmpAdapter::new().build_command(&ctx).unwrap();
        let receipt = crate::mcp_file_injection::receipt_path(dir.path(), "omp");
        assert!(
            crate::mcp_file_injection::read_receipt(&receipt).contains("ctx7"),
            "first sync must record ownership before testing cleanup"
        );
        assert!(dir.path().join(".omp").join("mcp.json").exists());

        ctx.skip_mcp = true;
        OmpAdapter::new().build_command(&ctx).unwrap();

        let target = dir.path().join(".omp").join("mcp.json");
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
        assert_eq!(
            value["mcpServers"].as_object().unwrap().len(),
            0,
            "skip_mcp must clear managed entries (omp reads the file live)"
        );
    }

    #[test]
    fn user_owned_entry_with_same_name_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let tool_dir = dir.path().join(".omp");
        std::fs::create_dir_all(&tool_dir).unwrap();
        std::fs::write(
            tool_dir.join("mcp.json"),
            json!({"mcpServers":{"ctx7":{"command":"user-own"}}}).to_string(),
        )
        .unwrap();
        let mut ctx = context(None);
        ctx.data_dir = dir.path().join("isolated-data");
        ctx.project_path = dir.path().to_string_lossy().into_owned();
        ctx.workspace_mcp_servers =
            BTreeMap::from([("ctx7".to_string(), json!({"command":"ccpanes-version"}))]);

        OmpAdapter::new().build_command(&ctx).unwrap();

        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(tool_dir.join("mcp.json")).unwrap())
                .unwrap();
        assert_eq!(value["mcpServers"]["ctx7"]["command"], "user-own");
    }
}
