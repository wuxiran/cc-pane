//! Gemini CLI 适配器

use crate::descriptor::{
    AcpDescriptor, AcpProgram, CliDescriptor, EndpointPreference, HomeDescriptor,
    InstallDescriptor, InstallMethod, ProviderEnvDescriptor, WslInstall, ANY_OS, GEMINI_API_BASE,
    UNIX,
};
use crate::launch_args::{
    build_launch_args, push_flag, push_model, LaunchArgs, LaunchArgsInput, LaunchOption,
};
use crate::{
    CliAdapterContext, CliCommandResult, CliToolAdapter, CliToolCapabilities, CliToolInfo,
};
use anyhow::Result;
use std::path::{Path, PathBuf};
use tracing::info;

/// 静态知识（docs/124 descriptor 组）。
pub(crate) const DESCRIPTOR: CliDescriptor = CliDescriptor {
    id: "gemini",
    display_name: "Gemini CLI",
    product_name: "Gemini CLI",
    short_name: "Gemini",
    executable: "gemini",
    always_auto_approves: false,
    // `GEMINI_CLI_HOME` 替换的是**用户主目录**，数据在它下面的 `.gemini` 里。
    home: Some(HomeDescriptor {
        dir_env_var: "GEMINI_CLI_HOME",
        default_rel_home: "",
        data_subdir: Some(".gemini"),
        transcript_subdir: None,
        shared: &[
            ".gemini/settings.json",
            ".gemini/GEMINI.md",
            ".gemini/AGENTS.md",
            ".gemini/skills",
            ".gemini/commands",
            ".gemini/extensions",
            ".gemini/policies",
            ".gemini/agents",
            ".agents/skills",
        ],
        isolated: &[
            ".gemini/oauth_creds.json",
            ".gemini/google_accounts.json",
            ".gemini/gemini-credentials.json",
            ".gemini/mcp-oauth-tokens.json",
            ".gemini/installation_id",
            ".gemini/tmp",
            ".gemini/history",
            ".gemini/projects.json",
        ],
        // 默认把 OAuth 凭据放在 `<目录>/.gemini/oauth_creds.json`（按目录分开）；但环境里若有
        // `GEMINI_FORCE_ENCRYPTED_FILE_STORAGE=true`，它会改用系统钥匙串里同一个条目（不分目录）。
        // 登录账号显式关掉它，保证各账号的凭据互不覆盖。
        isolation_env: Some(("GEMINI_FORCE_ENCRYPTED_FILE_STORAGE", "false")),
    }),
    install: InstallDescriptor {
        homepage: Some("https://github.com/google-gemini/gemini-cli"),
        methods: &[
            InstallMethod::new("Homebrew", "brew install gemini-cli", UNIX, Some("brew")),
            InstallMethod::new(
                "npm",
                "npm install -g @google/gemini-cli",
                ANY_OS,
                Some("npm"),
            ),
        ],
        npm_package: Some("@google/gemini-cli"),
        pypi_package: None,
        self_update: None,
        wsl: Some(WslInstall::Npm),
        missing_hint: None,
    },
    provider_env: ProviderEnvDescriptor {
        conflict_vars: &["GEMINI_API_KEY", "GOOGLE_API_KEY", "GEMINI_API_BASE"],
        telemetry_opt_out: &[("GEMINI_TELEMETRY_ENABLED", "false")],
        endpoint: EndpointPreference::Gemini,
        gemini_base_url_var: GEMINI_API_BASE,
    },
    acp: Some(AcpDescriptor {
        label: "Gemini CLI",
        program: AcpProgram::Native,
        args: &["--acp"],
        requirement: "Google Gemini CLI (native ACP)",
        env: &[],
        registry_id: Some("gemini"),
    }),
};

pub struct GeminiAdapter {
    info: CliToolInfo,
    caps: CliToolCapabilities,
}

impl GeminiAdapter {
    pub fn new() -> Self {
        Self {
            info: DESCRIPTOR.tool_info(),
            caps: CliToolCapabilities {
                supports_provider: true,
                supports_resume: false,
                // 按会话 system-defaults 文件注入（GEMINI_CLI_SYSTEM_DEFAULTS_PATH）
                supports_mcp: true,
                supports_system_prompt: false,
                supports_workspace: false,
                supports_project_hooks: false,
                supports_issued_session_id: false,
                supports_rpc: false,
                supports_structured_result: false,
                // `--approval-mode=yolo`（`--yolo` 已标 deprecated，且两者互斥）
                supports_yolo: true,
                supports_orchestrated_launch: false,
                // build_command 不消费任何 per-launch 参数键
                supports_effort_option: false,
                supports_verbose_option: false,
                supports_max_turns_option: false,
                compatible_provider_types: vec!["gemini".into()],
            },
        }
    }
}

/// 白名单为空时 Gemini 视为不过滤（`mcp-client-manager.ts`：`allowedNames.length > 0` 才生效），
/// 所以「一个都不放行」要传一个不可能存在的名字。
const NO_SERVER_SENTINEL: &str = "__ccpanes_no_mcp__";

/// 隔离白名单：本次写进项目文件的条目 + 启动档显式允许的名字（用户自己配置、被启动档选中的
/// server 照常连接）。逗号分隔——参数本身支持逗号与重复两种写法；server 名经
/// `is_valid_server_name` 校验，不含逗号。
fn allowed_server_names(ctx: &CliAdapterContext, injected: &[String]) -> String {
    let mut names: Vec<&str> = injected
        .iter()
        .chain(&ctx.allowed_mcp_server_ids)
        .map(String::as_str)
        .filter(|name| !name.is_empty() && !name.contains(','))
        .collect();
    names.sort_unstable();
    names.dedup();
    if names.is_empty() {
        return NO_SERVER_SENTINEL.to_string();
    }
    names.join(",")
}

impl Default for GeminiAdapter {
    fn default() -> Self {
        Self::new()
    }
}

/// Gemini CLI 的用户目录。
fn gemini_user_dir() -> Option<PathBuf> {
    crate::discovery::env_dir("GEMINI_CLI_HOME")
        .or_else(dirs::home_dir)
        .map(|home| home.join(".gemini"))
}

/// `httpUrl` = Streamable HTTP，`url` 没写类型时 = SSE；两个都有时 `httpUrl` 优先。
fn parse_gemini_user_mcp(content: &str) -> Result<Vec<crate::discovery::UserMcpServer>, String> {
    use crate::discovery::{parse_user_mcp, UserMcpDialect, UserMcpFormat};
    parse_user_mcp(
        content,
        &UserMcpDialect {
            format: UserMcpFormat::Json,
            servers_keys: &["mcpServers"],
            url_keys: &[("httpUrl", "http"), ("url", "sse")],
            header_keys: &["headers"],
        },
    )
}

impl CliToolAdapter for GeminiAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        &self.caps
    }

    /// `~/.gemini/skills`；`GEMINI_CLI_HOME` 换的是 `.gemini` 的**父目录**
    /// （gemini-cli docs/reference/configuration.md，0.72.0 `gemini skills list` 实测）。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        gemini_user_dir().map(|dir| dir.join("skills"))
    }

    fn project_skill_roots(&self) -> &'static [&'static str] {
        &[".agents/skills", ".gemini/skills"]
    }

    /// `.gemini/settings.json` 的 `mcpServers`（0.72.0 `gemini mcp list` 实测）。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        crate::discovery::UserMcpConfig::at(
            gemini_user_dir().map(|dir| dir.join("settings.json")),
            parse_gemini_user_mcp,
        )
    }

    /// docs/110：
    /// - MCP：按会话 system-defaults 文件（`GEMINI_CLI_SYSTEM_DEFAULTS_PATH`），每会话一份；
    ///   ccpanes 经 ctl stdio 代理（launchId 经 `env` 块转发）或 HTTP 占位符；远程 HTTP / SSE 的
    ///   请求头写成 `${VAR}` 占位符。
    /// - 隔离（批 3）：`--allowed-mcp-server-names` 按次启动白名单，用户 / 扩展 / 项目里的其他
    ///   server 一律不连（gemini-cli `packages/cli/src/config/config.ts`：给了这个参数就覆盖
    ///   `mcp.allowed`，且不再看 `mcp.excluded`）。
    /// - 技能：没有临时挂载参数，也没有提示词通道。WSL / SSH 只能裸启动。
    fn injection_profile(&self) -> crate::InjectionProfile {
        use crate::injection_profile::*;
        let mut profile = InjectionProfile::unsupported();
        profile.mcp = project_file_mcp(true, true, vec![McpTransport::Sse]);
        profile.mcp.ccpanes = McpChannel::SessionFile;
        profile.mcp.isolation = McpIsolation::Full;
        profile
    }

    /// 续接、系统提示词、推理档位等没有对应的启动面，上报为已丢弃。
    fn launch_args(&self, input: &LaunchArgsInput<'_>) -> Result<LaunchArgs> {
        let mut args = Vec::new();
        push_model(&mut args, input);
        if input.yolo_mode {
            args.push("--approval-mode=yolo".to_string());
        }
        if let Some(names) = input.allowed_mcp_servers.as_ref() {
            push_flag(&mut args, "--allowed-mcp-server-names", names);
        }
        // [PROMPT] 位置参数，必须在所有 option 之后
        args.extend(input.initial_prompt.map(str::to_string));
        Ok(LaunchArgs {
            args,
            env: Default::default(),
            dropped: input.dropped(&[
                LaunchOption::Resume,
                LaunchOption::SystemPrompt,
                LaunchOption::Effort,
                LaunchOption::Verbose,
                LaunchOption::MaxTurns,
                LaunchOption::ExtraArgs,
            ]),
        })
    }

    fn build_command(&self, ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        info!(
            session_id = %ctx.session_id,
            "gemini: building command"
        );

        // MCP：按会话的 system-defaults 文件（`GEMINI_CLI_SYSTEM_DEFAULTS_PATH`，见
        // project_mcp_dialects::GEMINI）：最低优先级层、`mcpServers` 按名浅合并，用户 / 项目设置
        // 原样生效，项目目录里不写任何东西，也不受文件夹信任限制。ctl 代理可用时走代理（Gemini
        // 会清洗 stdio 子进程的敏感环境变量，`env` 块显式转发实例与 launchId），否则 HTTP 占位符。
        // 需要支持该变量的 Gemini CLI（0.72.0 文档核对；0.1.x 不认，此时只是没有注入）。
        let mcp = crate::project_mcp::sync_for_launch(
            ctx,
            &crate::project_mcp_dialects::GEMINI,
            &crate::project_mcp::ccpanes_proxy_or_http(ctx),
        );

        let mut input = LaunchArgsInput::local(ctx);
        input.allowed_mcp_servers = ctx
            .disable_unlisted_mcp_servers
            .then(|| allowed_server_names(ctx, &mcp.servers));
        let args = build_launch_args(self, &ctx.session_id, &input)?.args;

        let (command, args) = ctx.resolve_launch(&self.info.executable, args)?;

        Ok(CliCommandResult {
            command,
            args,
            env_remove: vec![],
            env_inject: mcp.env,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn context(yolo_mode: bool) -> CliAdapterContext {
        CliAdapterContext {
            session_id: "session-1".to_string(),
            project_path: "/repo".to_string(),
            workspace_path: None,
            provider: None,
            executable_override: Some("gemini-test".to_string()),
            issued_session_id: None,
            yolo_mode,
            launch_id: None,
            resume_id: None,
            skip_mcp: false,
            skip_ccpanes_mcp: false,
            append_system_prompt: None,
            initial_prompt: Some("hi".to_string()),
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
    fn yolo_mode_uses_approval_mode_flag_before_prompt() {
        let adapter = GeminiAdapter::new();
        let plain = adapter.build_command(&context(false)).unwrap().args;
        assert!(!plain.iter().any(|arg| arg.starts_with("--approval-mode")));

        let args = adapter.build_command(&context(true)).unwrap().args;
        let yolo = args
            .iter()
            .position(|arg| arg == "--approval-mode=yolo")
            .expect("approval flag");
        let prompt = args.iter().position(|arg| arg == "hi").expect("prompt");
        assert!(yolo < prompt);
        // `--yolo` 与 `--approval-mode` 互斥，绝不能同时出现
        assert!(!args.iter().any(|arg| arg == "--yolo" || arg == "-y"));
        assert!(adapter.capabilities().supports_yolo);
    }

    /// docs/110 批 3：隔离 = `--allowed-mcp-server-names`（排在 prompt 前）；空白名单用哨兵名。
    #[test]
    fn isolation_passes_allowlist_before_prompt() {
        let adapter = GeminiAdapter::new();
        let plain = adapter.build_command(&context(false)).unwrap().args;
        assert!(!plain.iter().any(|arg| arg == "--allowed-mcp-server-names"));

        let mut ctx = context(false);
        ctx.disable_unlisted_mcp_servers = true;
        let args = adapter.build_command(&ctx).unwrap().args;
        let flag = args
            .iter()
            .position(|arg| arg == "--allowed-mcp-server-names")
            .expect("allowlist flag");
        assert_eq!(args[flag + 1], NO_SERVER_SENTINEL);
        assert_eq!(args.last().map(String::as_str), Some("hi"));

        ctx.allowed_mcp_server_ids = vec!["zeta".to_string(), "alpha".to_string()];
        let names = allowed_server_names(&ctx, &["ccpanes".to_string(), "alpha".to_string()]);
        assert_eq!(names, "alpha,ccpanes,zeta");
    }
}
