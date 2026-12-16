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
#[path = "omp_tests.rs"]
mod tests;
