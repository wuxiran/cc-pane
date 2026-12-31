//! fx 适配器
//!
//! 文档：<https://fx.sh>、<https://fx.sh/docs>
//! - 安装：`curl -fsSL https://fx.sh/setup.sh | bash`（默认落 `~/.local/bin/fx`，
//!   可被 `FX_INSTALL_DIR` 覆盖）或 Homebrew `fx-agent`；登录 `fx login` /
//!   首次启动的 Welcome 页。MCP 配置位于 `~/.fx/mcp.json`（用户自管，本期不注入）。
//! - `fx` 直接进交互会话；`fx ask "<request>"` 是非交互一次性请求，不适合面板，
//!   文档没有「带初始 prompt 进交互会话」的 flag，initial_prompt 显式忽略。
//! - `fx -c` / `fx -r` 是续接 / 选择会话，但 cc-pane 无 fx 会话索引；权限只有会话内
//!   `/permissions`，无启动 flag。
//!
//! 本机未安装、未实机验证；能力位一律按「查不到官方依据即 false」保守声明：
//! 无托管 Provider（凭证走 CLI 自己的登录态 / 环境变量）、无 resume 会话来源、
//! 无 MCP / 系统提示 / YOLO 注入面。只做裸启动 + 用户显式填写的 `extraArgs` 透传。

use crate::descriptor::{
    AcpDescriptor, AcpProgram, CliDescriptor, EndpointPreference, InstallDescriptor, InstallMethod,
    ProviderEnvDescriptor, GEMINI_API_BASE, SCRIPT, UNIX,
};
use crate::launch_args::{build_launch_args, LaunchArgs, LaunchArgsInput, LaunchOption};
use crate::{
    extra_args_from_options, CliAdapterContext, CliCommandResult, CliToolAdapter,
    CliToolCapabilities, CliToolInfo,
};
use anyhow::Result;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tracing::info;

/// 静态知识（docs/124 descriptor 组）。
pub(crate) const DESCRIPTOR: CliDescriptor = CliDescriptor {
    id: "fx",
    display_name: "fx",
    product_name: "fx",
    short_name: "fx",
    executable: "fx",
    always_auto_approves: false,
    home: None,
    install: InstallDescriptor {
        homepage: None,
        methods: &[
            InstallMethod::new(SCRIPT, "curl -fsSL https://fx.sh/setup.sh | bash", UNIX, Some("curl")),
        ],
        npm_package: None,
        pypi_package: None,
        self_update: None,
        wsl: None,
        missing_hint: Some("Install fx with: curl -fsSL https://fx.sh/setup.sh | bash (or Homebrew: fx-agent), then run: fx login"),
    },
    provider_env: ProviderEnvDescriptor {
        // 不接托管 Provider（compatible_provider_types 为空），凭证完全由 CLI 自身登录态或用户
        // 环境变量提供，这里不清任何继承变量，避免误删用户的原生凭证。
        conflict_vars: &[],
        telemetry_opt_out: &[],
        endpoint: EndpointPreference::ProviderPrimary,
        gemini_base_url_var: GEMINI_API_BASE,
    },
    acp: Some(AcpDescriptor {
        label: "fx",
        program: AcpProgram::Native,
        args: &["acp"],
        requirement: "fx >= 0.0.13 (curl -fsSL https://fx.sh/setup.sh | bash; fx login)",
        env: &[],
        registry_id: None,
        executable_env: None,
    }),
};

pub struct FxAdapter {
    info: CliToolInfo,
    caps: CliToolCapabilities,
}

impl FxAdapter {
    pub fn new() -> Self {
        Self {
            info: DESCRIPTOR.tool_info(),
            caps: CliToolCapabilities {
                // 凭证由 CLI 自身登录态 / 环境变量提供（见模块头），不接托管 Provider
                supports_provider: false,
                // `fx -c/-r` 存在，但 cc-pane 无 fx 会话索引，没有 resume id 来源
                supports_resume: false,
                supports_mcp: false,
                supports_system_prompt: false,
                supports_workspace: false,
                supports_project_hooks: false,
                supports_issued_session_id: false,
                supports_rpc: false,
                supports_structured_result: false,
                // 权限只有会话内 `/permissions`，无启动 flag
                supports_yolo: false,
                supports_orchestrated_launch: false,
                // build_command 不消费任何 per-launch 参数键
                supports_effort_option: false,
                supports_verbose_option: false,
                supports_max_turns_option: false,
                compatible_provider_types: Vec::new(),
            },
        }
    }
}

impl Default for FxAdapter {
    fn default() -> Self {
        Self::new()
    }
}

/// `mcp` 是旧文件的顶层键；`command` 可以是数组（fx.sh/docs/capabilities/mcp/protocol）。
fn parse_fx_user_mcp(content: &str) -> Result<Vec<crate::discovery::UserMcpServer>, String> {
    use crate::discovery::{parse_user_mcp, UserMcpDialect, UserMcpFormat};
    parse_user_mcp(
        content,
        &UserMcpDialect {
            format: UserMcpFormat::Json,
            servers_keys: &["mcpServers", "mcp"],
            url_keys: &[("url", "http")],
            header_keys: &["headers"],
        },
    )
}

impl CliToolAdapter for FxAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        &self.caps
    }

    /// `~/.fx/skills`（fx.sh/docs/capabilities/skills；本机未装，未实机）。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        dirs::home_dir().map(|home| home.join(".fx").join("skills"))
    }

    /// `~/.fx/mcp.json`（fx.sh/docs/capabilities/mcp；本机未装，未实机）。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        crate::discovery::UserMcpConfig::at(
            dirs::home_dir().map(|home| home.join(".fx").join("mcp.json")),
            parse_fx_user_mcp,
        )
    }

    /// 不注入 MCP / 技能；本机与 WSL 裸启动，SSH 启动面未实机验证，不放开
    /// （前端启动菜单 / 启动器读 `runtimes.ssh.launch` 判定）。
    fn injection_profile(&self) -> crate::InjectionProfile {
        let mut profile = crate::InjectionProfile::unsupported();
        profile.runtimes.ssh = crate::RuntimeInjection::unavailable();
        profile
    }

    fn launch_args(&self, input: &LaunchArgsInput<'_>) -> Result<LaunchArgs> {
        // initial_prompt 不消费：文档没有交互模式的初始 prompt 入口（见模块头）
        Ok(LaunchArgs {
            args: extra_args_from_options(input.adapter_options),
            env: Default::default(),
            dropped: input.dropped(&[
                LaunchOption::Prompt,
                LaunchOption::Resume,
                LaunchOption::SystemPrompt,
                LaunchOption::Yolo,
                LaunchOption::Model,
                LaunchOption::Effort,
                LaunchOption::Verbose,
                LaunchOption::MaxTurns,
            ]),
        })
    }

    fn build_command(&self, ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        let args = build_launch_args(self, &ctx.session_id, &LaunchArgsInput::local(ctx))?.args;

        let (command, args) = ctx.resolve_launch(&self.info.executable, args)?;

        info!(
            session_id = %ctx.session_id,
            command = %command,
            args = ?args,
            "fx: building command"
        );

        Ok(CliCommandResult {
            command,
            args,
            env_remove: Vec::new(),
            env_inject: HashMap::new(),
        })
    }
}

#[cfg(test)]
#[path = "fx_tests.rs"]
mod tests;
