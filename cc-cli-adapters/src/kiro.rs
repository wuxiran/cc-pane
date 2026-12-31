//! Kiro CLI 适配器
//!
//! 文档：<https://kiro.dev/docs/cli/>、<https://kiro.dev/docs/reference/cli-commands/>
//! - 安装：`curl -fsSL https://cli.kiro.dev/install | bash`（落 `~/.local/bin/kiro-cli`）；
//!   登录 `kiro-cli login`，headless 场景可用 `KIRO_API_KEY`。
//! - 裸 `kiro-cli` 等价于 `kiro-cli chat`（交互会话）。官方文档列出
//!   `kiro-cli chat [INPUT]` 的位置参数作为首个问题——initial_prompt 走这条：
//!   有 prompt 时显式加 `chat` 子命令再追加 INPUT，无 prompt 时保持裸启动。
//! - `chat` 另有 `--resume/--resume-id`、`--trust-all-tools`、`--model`，但 cc-pane
//!   尚无 Kiro 会话索引（没有 resume id 来源），YOLO 也未实机验证，本期不接。
//!
//! 本机未安装、未实机验证；能力位一律按「查不到官方依据即 false」保守声明：
//! 无托管 Provider（凭证走 CLI 自己的登录态 / 环境变量）、无 resume 会话来源、
//! 无 MCP / 系统提示 / YOLO 注入面。只做裸启动 + 用户显式填写的 `extraArgs` 透传。

use crate::descriptor::{
    AcpDescriptor, AcpProgram, CliDescriptor, EndpointPreference, InstallDescriptor, InstallMethod,
    ProviderEnvDescriptor, GEMINI_API_BASE, SCRIPT, UNIX,
};
use crate::launch_args::{build_launch_args, nonblank, LaunchArgs, LaunchArgsInput, LaunchOption};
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
    id: "kiro",
    display_name: "Kiro CLI",
    product_name: "Kiro CLI",
    short_name: "Kiro",
    executable: "kiro-cli",
    always_auto_approves: false,
    home: None,
    install: InstallDescriptor {
        homepage: None,
        methods: &[
            InstallMethod::new(SCRIPT, "curl -fsSL https://cli.kiro.dev/install | bash", UNIX, Some("curl")),
        ],
        npm_package: None,
        pypi_package: None,
        self_update: None,
        wsl: None,
        missing_hint: Some("Install Kiro CLI with: curl -fsSL https://cli.kiro.dev/install | bash, then run: kiro-cli login"),
    },
    provider_env: ProviderEnvDescriptor {
        // 不接托管 Provider（compatible_provider_types 为空），凭证完全由 CLI 自身登录态或用户
        // 环境变量提供，这里不清任何继承变量，避免误删用户的原生凭证。
        conflict_vars: &[],
        telemetry_opt_out: &[],
        endpoint: EndpointPreference::ProviderPrimary,
        gemini_base_url_var: GEMINI_API_BASE,
    },
    // V3 引擎才说 ACP；`--auth-method=cli` 让访问令牌留在 Kiro 自己手里（同 T3 Code）。
    acp: Some(AcpDescriptor {
        label: "Kiro",
        program: AcpProgram::Native,
        args: &["acp", "--agent-engine=v3", "--auth-method=cli"],
        requirement: "Kiro CLI (curl -fsSL https://cli.kiro.dev/install | bash; kiro-cli login)",
        env: &[],
        registry_id: Some("kiro"),
        executable_env: None,
    }),
};

pub struct KiroAdapter {
    info: CliToolInfo,
    caps: CliToolCapabilities,
}

impl KiroAdapter {
    pub fn new() -> Self {
        Self {
            info: DESCRIPTOR.tool_info(),
            caps: CliToolCapabilities {
                // 凭证由 CLI 自身登录态 / 环境变量提供（见模块头），不接托管 Provider
                supports_provider: false,
                // `kiro-cli chat --resume-id` 存在，但 cc-pane 无 Kiro 会话索引，没有 resume id 来源
                supports_resume: false,
                supports_mcp: false,
                supports_system_prompt: false,
                supports_workspace: false,
                supports_project_hooks: false,
                supports_issued_session_id: false,
                supports_rpc: false,
                supports_structured_result: false,
                // `chat --trust-all-tools` 存在但未实机验证，暂不放开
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

impl Default for KiroAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl CliToolAdapter for KiroAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        &self.caps
    }

    /// `~/.kiro/skills`（kiro.dev/docs/skills；本机未装，未实机）。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        dirs::home_dir().map(|home| home.join(".kiro").join("skills"))
    }

    /// `~/.kiro/settings/mcp.json`，IDE 与 CLI 共用，Claude 同形
    /// （kiro.dev/docs/mcp/configuration；本机未装，未实机）。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        crate::discovery::UserMcpConfig::at(
            dirs::home_dir().map(|home| home.join(".kiro").join("settings").join("mcp.json")),
            crate::discovery::parse_claude_shape,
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
        let initial_prompt = input.initial_prompt.and_then(nonblank);
        let mut args = Vec::new();
        if initial_prompt.is_some() {
            // 位置参数 INPUT 属于 `chat` 子命令（官方 CLI 命令参考）
            args.push("chat".to_string());
        }
        args.extend(extra_args_from_options(input.adapter_options));
        args.extend(initial_prompt.map(str::to_string));
        Ok(LaunchArgs {
            args,
            env: Default::default(),
            dropped: input.dropped(&[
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
            "kiro: building command"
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
#[path = "kiro_tests.rs"]
mod tests;
