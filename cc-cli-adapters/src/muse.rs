//! Meta Muse Code 适配器
//!
//! 文档：<https://dev.meta.ai/docs/muse-code>
//! - 安装：`curl -fsSL https://dev.meta.ai/install.sh | bash`（默认落
//!   `~/.local/bin/muse`，可被 `MUSE_INSTALL_DIR` 覆盖；Windows 落
//!   `%LOCALAPPDATA%\Programs\muse`）；登录 `muse login` 或会话内 `/login`，
//!   非交互环境用 `META_API_KEY`。
//! - `muse` 直接进交互会话；`muse exec "<prompt>"` 是一次性执行，不适合面板，
//!   文档没有「带初始 prompt 进交互会话」的 flag，initial_prompt 显式忽略。
//! - 文档未列出 resume / 权限 / 模型 / MCP 的启动 flag。
//!
//! 本机未安装、未实机验证；能力位一律按「查不到官方依据即 false」保守声明：
//! 无托管 Provider（凭证走 CLI 自己的登录态 / 环境变量）、无 resume 会话来源、
//! 无 MCP / 系统提示 / YOLO 注入面。只做裸启动 + 用户显式填写的 `extraArgs` 透传。

use crate::descriptor::{
    AcpDescriptor, AcpProgram, CliDescriptor, EndpointPreference, InstallDescriptor, InstallMethod,
    ProviderEnvDescriptor, GEMINI_API_BASE, SCRIPT, UNIX, WINDOWS,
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
    id: "muse",
    display_name: "Muse Code",
    product_name: "Muse Code",
    short_name: "Muse Code",
    executable: "muse",
    always_auto_approves: false,
    home: None,
    install: InstallDescriptor {
        homepage: None,
        methods: &[
            InstallMethod::new(SCRIPT, "curl -fsSL https://dev.meta.ai/install.sh | bash", UNIX, Some("curl")),
            InstallMethod::new(SCRIPT, "irm https://dev.meta.ai/install.ps1 | iex", WINDOWS, None),
        ],
        npm_package: None,
        pypi_package: None,
        self_update: None,
        wsl: None,
        missing_hint: Some("Install Muse Code with: curl -fsSL https://dev.meta.ai/install.sh | bash (macOS/Linux) or irm https://dev.meta.ai/install.ps1 | iex (Windows), then run: muse login"),
    },
    provider_env: ProviderEnvDescriptor {
        // 不接托管 Provider（compatible_provider_types 为空），凭证完全由 CLI 自身登录态或用户
        // 环境变量提供，这里不清任何继承变量，避免误删用户的原生凭证。
        conflict_vars: &[],
        telemetry_opt_out: &[],
        endpoint: EndpointPreference::ProviderPrimary,
        gemini_base_url_var: GEMINI_API_BASE,
    },
    // Muse 的 ACP 仍是实验开关（ACP 官方注册表条目同样注入 `MUSE_EXPERIMENTAL_ACP`）。
    acp: Some(AcpDescriptor {
        label: "Muse Code",
        program: AcpProgram::Native,
        args: &["acp"],
        requirement: "Meta Muse Code CLI (muse login)",
        env: &[("MUSE_EXPERIMENTAL_ACP", "on")],
        registry_id: Some("muse-code"),
    }),
};

pub struct MuseAdapter {
    info: CliToolInfo,
    caps: CliToolCapabilities,
}

impl MuseAdapter {
    pub fn new() -> Self {
        Self {
            info: DESCRIPTOR.tool_info(),
            caps: CliToolCapabilities {
                // 凭证由 CLI 自身登录态 / 环境变量提供（见模块头），不接托管 Provider
                supports_provider: false,
                // 文档未列出 resume flag，也无会话索引
                supports_resume: false,
                supports_mcp: false,
                supports_system_prompt: false,
                supports_workspace: false,
                supports_project_hooks: false,
                supports_issued_session_id: false,
                supports_rpc: false,
                supports_structured_result: false,
                // 文档未列出权限绕过 flag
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

impl Default for MuseAdapter {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_muse_user_mcp(content: &str) -> Result<Vec<crate::discovery::UserMcpServer>, String> {
    use crate::discovery::{parse_user_mcp, UserMcpDialect, UserMcpFormat};
    parse_user_mcp(
        content,
        &UserMcpDialect {
            format: UserMcpFormat::Json,
            servers_keys: &["mcp_servers"],
            url_keys: &[("url", "http")],
            header_keys: &["headers"],
        },
    )
}

impl CliToolAdapter for MuseAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        &self.caps
    }

    /// `$XDG_CONFIG_HOME/muse/skills`（dev.meta.ai/docs/muse-code/extending；本机未装，未实机）。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        crate::discovery::xdg_config_dir("muse").map(|dir| dir.join("skills"))
    }

    /// `$XDG_CONFIG_HOME/muse/settings.json` 的 `mcp_servers`
    /// （dev.meta.ai/docs/muse-code/configuration、extending；本机未装，未实机）。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        crate::discovery::UserMcpConfig::at(
            crate::discovery::xdg_config_dir("muse").map(|dir| dir.join("settings.json")),
            parse_muse_user_mcp,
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
            "muse: building command"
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
mod tests {
    use super::*;
    use serde_json::json;

    fn context() -> CliAdapterContext {
        CliAdapterContext {
            session_id: "session-1".to_string(),
            project_path: "/project".to_string(),
            workspace_path: Some("/workspace".to_string()),
            provider: None,
            executable_override: Some("muse-test".to_string()),
            issued_session_id: None,
            yolo_mode: false,
            launch_id: None,
            resume_id: None,
            skip_mcp: false,
            skip_ccpanes_mcp: false,
            append_system_prompt: None,
            initial_prompt: None,
            orchestrator_port: None,
            orchestrator_token: None,
            data_dir: std::env::temp_dir(),
            shared_mcp_urls: HashMap::new(),
            shared_mcp_stdio: Default::default(),
            shared_mcp_remote: Default::default(),
            hub_covered_mcp_servers: Vec::new(),
            allowed_mcp_server_ids: Vec::new(),
            disable_unlisted_mcp_servers: false,
            skill_mount_paths: Vec::new(),
            workspace_mcp_servers: Default::default(),
            adapter_options: HashMap::new(),
        }
    }

    #[test]
    fn bare_launch_ignores_unsupported_inputs() {
        let mut ctx = context();
        ctx.yolo_mode = true;
        ctx.resume_id = Some("previous-session".to_string());
        ctx.append_system_prompt = Some("Follow the repository instructions".to_string());
        ctx.adapter_options
            .insert("effort".to_string(), json!("high"));

        let result = MuseAdapter::new().build_command(&ctx).unwrap();

        assert_eq!(result.command, "muse-test");
        assert!(result.args.is_empty(), "unexpected args: {:?}", result.args);
        assert!(result.env_inject.is_empty());
        assert!(result.env_remove.is_empty());
    }

    #[test]
    fn initial_prompt_is_ignored() {
        let mut ctx = context();
        ctx.initial_prompt = Some("Inspect the issue".to_string());

        let result = MuseAdapter::new().build_command(&ctx).unwrap();

        assert!(result.args.is_empty());
    }

    #[test]
    fn extra_args_pass_through() {
        let mut ctx = context();
        ctx.adapter_options
            .insert("extraArgs".to_string(), json!(["--foo", " ", "bar"]));

        let result = MuseAdapter::new().build_command(&ctx).unwrap();

        assert_eq!(result.args, vec!["--foo", "bar"]);
    }

    #[test]
    fn capabilities_are_conservative() {
        let adapter = MuseAdapter::new();
        let info = adapter.info();
        assert_eq!(info.id, "muse");
        assert_eq!(info.executable, "muse");

        let caps = adapter.capabilities();
        assert!(!caps.supports_provider);
        assert!(!caps.supports_resume);
        assert!(!caps.supports_mcp);
        assert!(!caps.supports_system_prompt);
        assert!(!caps.supports_workspace);
        assert!(!caps.supports_project_hooks);
        assert!(!caps.supports_issued_session_id);
        assert!(!caps.supports_rpc);
        assert!(!caps.supports_structured_result);
        assert!(!caps.supports_yolo);
        assert!(!caps.supports_orchestrated_launch);
        assert!(!caps.supports_effort_option);
        assert!(!caps.supports_verbose_option);
        assert!(!caps.supports_max_turns_option);
        assert!(caps.compatible_provider_types.is_empty());
        assert!(!adapter.can_report_task_result());
        let profile = adapter.injection_profile();
        assert!(profile.runtimes.wsl.launch);
        assert!(!profile.runtimes.ssh.launch);
        assert!(!profile.mcp.shared);
        assert!(adapter.skill_delivery_modes().is_empty());
    }
}
