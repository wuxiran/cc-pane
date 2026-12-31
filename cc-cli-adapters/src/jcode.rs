//! Jcode CLI 适配器
//!
//! Jcode 是 Rust 编写的客户端-服务器架构编码代理：`jcode` 直接进 TUI，会话由
//! 后台 daemon 持有。启动面要点（v0.84.0 实机验证）：
//! - `--provider anthropic-api` 把 jcode 钉在 env 凭证驱动的 Anthropic 直连
//!   通道上，避免 auto-detect 偏向用户自己的订阅 OAuth。凭证由启动核心统一
//!   注入通用 Provider env（`ANTHROPIC_API_KEY` / `ANTHROPIC_BASE_URL`，
//!   jcode 原生读取），适配器只负责钉通道，绝不把密钥放进命令行。
//! - `--no-update` 默认注入：jcode 的自动更新会触发 daemon 重载二进制
//!   （`auto_server_reload`），面板启动要求确定性。
//! - TUI **不接受位置参数 prompt**（clap 会报 unrecognized subcommand），
//!   也没有 yolo / `--append-system-prompt` / `--mcp-config` flag。对应的
//!   启动输入在此显式忽略。
//! - MCP（docs/104）：jcode 原生**实时读取**项目 `.jcode/mcp.json` /
//!   `.mcp.json` / `.claude/mcp.json`（Claude 同形），但**只认 stdio**
//!   server（http/sse 解析后跳过）；`--mcp-tools` 只是暴露模式开关
//!   （auto/eager/deferred，默认 auto，实机 --help 确认），不是启停。
//!   注入面 = 启动时把有效集合同步进 `<项目>/.jcode/mcp.json`（收据驱动，
//!   见 [`crate::mcp_file_injection`]）：层条目取 stdio 型、共享 MCP 取
//!   原始 stdio 定义（绕过 HTTP 桥）、ccpanes 内置走 cc-panes-ctl
//!   mcp-proxy 的 stdio 包装。http/sse 型层条目跳过并上报。
//! - effort 走 env：`JCODE_ANTHROPIC_REASONING_EFFORT` /
//!   `JCODE_OPENAI_REASONING_EFFORT`。jcode 档位 `none|minimal|low|medium|
//!   high|xhigh|max` 完整覆盖 cc-pane 六档，直接透传。
//! - `--resume <ID|名字>` flag 已接线，但 `supports_resume` 暂为 false：
//!   jcode 会话落盘在 `~/.jcode/sessions/`（含 sessions-index.json），
//!   cc-pane 尚无对应 session index parser，没有 resume id 来源。

use crate::descriptor::{
    AcpDescriptor, AcpProgram, CliDescriptor, EndpointPreference, InstallDescriptor, InstallMethod,
    ProviderEnvDescriptor, GEMINI_API_BASE, SCRIPT, UNIX, WINDOWS,
};
use crate::launch_args::{
    build_launch_args, nonblank, push_flag, push_model, LaunchArgs, LaunchArgsInput, LaunchOption,
    LaunchRuntime,
};
use crate::{
    effort_from_options, extra_args_from_options, CliAdapterContext, CliCommandResult,
    CliToolAdapter, CliToolCapabilities, CliToolInfo,
};
use anyhow::Result;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

/// effort 档位透传的 env（anthropic 通道与 openai 通道各一个，jcode 按
/// 当前 provider 家族取用；同时注入两个避免 managed provider 切换时漏配）。
const JCODE_ANTHROPIC_EFFORT_ENV: &str = "JCODE_ANTHROPIC_REASONING_EFFORT";
const JCODE_OPENAI_EFFORT_ENV: &str = "JCODE_OPENAI_REASONING_EFFORT";

/// 静态知识（docs/124 descriptor 组）。
pub(crate) const DESCRIPTOR: CliDescriptor = CliDescriptor {
    id: "jcode",
    display_name: "Jcode",
    product_name: "JCode",
    short_name: "Jcode",
    executable: "jcode",
    // TUI 无审批层
    always_auto_approves: true,
    home: None,
    install: InstallDescriptor {
        homepage: Some("https://jcode.sh"),
        methods: &[
            InstallMethod::new(SCRIPT, "curl -fsSL https://jcode.sh/install | bash", UNIX, Some("curl")),
            InstallMethod::new(SCRIPT, "irm https://jcode.sh/install.ps1 | iex", WINDOWS, None),
        ],
        npm_package: None,
        pypi_package: None,
        self_update: None,
        wsl: None,
        missing_hint: Some("Install Jcode with: curl -fsSL https://jcode.sh/install | bash (macOS/Linux) or irm https://jcode.sh/install.ps1 | iex (Windows)"),
    },
    provider_env: ProviderEnvDescriptor {
        // jcode 原生读取 ANTHROPIC_*（anthropic-api 通道）与 OPENAI_API_KEY，
        // 且有自己的 JCODE_* 覆盖变量。managed 启动前清掉继承值，防止用户
        // shell 里的凭证/端点覆盖本次托管 Provider；`-p`/`--model` flag 虽然
        // 优先于 JCODE_PROVIDER/JCODE_MODEL，仍一并清除保持启动确定性。
        conflict_vars: &[
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_OAUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "OPENAI_API_KEY",
            "JCODE_API_KEY",
            "JCODE_API_BASE",
            "JCODE_ANTHROPIC_API_BASE",
            "JCODE_ANTHROPIC_AUTH",
            "JCODE_PROVIDER",
            "JCODE_MODEL",
        ],
        telemetry_opt_out: &[],
        endpoint: EndpointPreference::Anthropic,
        gemini_base_url_var: GEMINI_API_BASE,
    },
    acp: Some(AcpDescriptor {
        label: "Jcode",
        program: AcpProgram::Native,
        args: &["acp"],
        requirement: "Jcode CLI (native ACP)",
        env: &[],
        registry_id: None,
        executable_env: None,
    }),
};

pub struct JcodeAdapter {
    info: CliToolInfo,
    caps: CliToolCapabilities,
}

impl JcodeAdapter {
    pub fn new() -> Self {
        Self {
            info: DESCRIPTOR.tool_info(),
            caps: CliToolCapabilities {
                supports_provider: true,
                // flag 已接线但没有 resume id 来源（会话索引未接入，见模块头）
                supports_resume: false,
                // jcode 原生实时读项目 .jcode/mcp.json（仅 stdio），启动期由
                // mcp_file_injection 收据驱动同步（docs/104）
                supports_mcp: true,
                // 无 --append-system-prompt；jcode 的项目指令机制是 AGENTS.md
                supports_system_prompt: false,
                supports_workspace: false,
                // JCODE_HOOK_SESSION_START/END、TURN_START/END、PRE/POST_TOOL
                // env 钩子存在，是后续接入状态跟踪/通知的通道，本期未接
                supports_project_hooks: false,
                supports_issued_session_id: false,
                // jcode 有 `jcode acp`（Agent Client Protocol 适配），但
                // cc-pane 的结构化 RPC 服务目前只接了 Pi
                supports_rpc: false,
                supports_structured_result: false,
                // jcode 没有 yolo/跳过权限模式（二进制中不存在该概念）
                supports_yolo: false,
                supports_orchestrated_launch: false,
                supports_effort_option: true,
                // --trace 是 stderr 调试日志，会污染 TUI 面板，不作为 verbose 映射
                supports_verbose_option: false,
                supports_max_turns_option: false,
                // anthropic 直连（ANTHROPIC_API_KEY）与中转（+ANTHROPIC_BASE_URL）
                // 均由通用 Provider env 覆盖，jcode 原生读取
                compatible_provider_types: vec!["anthropic".into(), "proxy".into()],
            },
        }
    }

    /// managed anthropic/proxy Provider 需要钉 `--provider anthropic-api`。
    fn pins_anthropic_api(provider: Option<&crate::CliProvider>) -> bool {
        provider.is_some_and(|provider| {
            matches!(provider.provider_type.as_str(), "anthropic" | "proxy")
        })
    }
}

impl Default for JcodeAdapter {
    fn default() -> Self {
        Self::new()
    }
}

/// 顶层键 `servers`，`mcpServers` 是它的别名（crates/jcode-base/src/mcp/protocol.rs）。
fn parse_jcode_user_mcp(content: &str) -> Result<Vec<crate::discovery::UserMcpServer>, String> {
    use crate::discovery::{parse_user_mcp, UserMcpDialect, UserMcpFormat};
    parse_user_mcp(
        content,
        &UserMcpDialect {
            format: UserMcpFormat::Json,
            servers_keys: &["mcpServers", "servers"],
            url_keys: &[("url", "http")],
            header_keys: &["headers"],
        },
    )
}

impl CliToolAdapter for JcodeAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        &self.caps
    }

    /// `$JCODE_HOME/skills`（默认 `~/.jcode/skills`；jcode crates/jcode-storage `jcode_dir`）。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        crate::discovery::env_or_home("JCODE_HOME", ".jcode").map(|home| home.join("skills"))
    }

    fn project_skill_roots(&self) -> &'static [&'static str] {
        &[".agents/skills", ".claude/skills", ".jcode/skills"]
    }

    /// `$JCODE_HOME/mcp.json`（1jehuang/jcode docs/MCP_REMOTE.md；本机未装，未实机）。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        crate::discovery::UserMcpConfig::at(
            crate::discovery::env_or_home("JCODE_HOME", ".jcode").map(|home| home.join("mcp.json")),
            parse_jcode_user_mcp,
        )
    }

    /// docs/110 批 0：当前代码的真实注入面（不是目标形态），守卫见 tests/injection_profile_honesty.rs。
    /// - MCP：写项目级 `.jcode/mcp.json`；ccpanes 经 ctl stdio 代理，身份来自各会话继承的环境变量
    ///   （参数里不再写 launchId）；远程 HTTP / SSE 带 `${VAR}` 占位的请求头（v0.96+ 才认，旧版跳过）。
    /// - 技能：没有人写 `~/.jcode/skills`，也没有提示词通道——此前 UI 显示「可用」是误报。
    /// - SSH 启动面未验证，不开放。
    fn injection_profile(&self) -> crate::InjectionProfile {
        use crate::injection_profile::*;
        InjectionProfile {
            mcp: McpInjection {
                ccpanes: McpChannel::StdioProxy,
                ctl_proxy: true,
                shared: true,
                workspace: true,
                transports: vec![
                    McpTransport::StdioBridge,
                    McpTransport::Http,
                    McpTransport::Sse,
                ],
                remote_headers: true,
                isolation: McpIsolation::DeclareOnly,
                launch_identity: true,
                hub: false,
            },
            skills: SkillsInjection {
                mount: SkillMount::None,
                prompt_fallback: false,
                native_sources: vec![],
            },
            runtimes: InjectionRuntimes {
                wsl: RuntimeInjection::launch_only(),
                ssh: RuntimeInjection::unavailable(),
            },
        }
    }

    /// jcode 的全局技能目录，SKILL.md 布局与 Claude 一致（实机确认
    /// `~/.jcode/skills/<name>/SKILL.md`），默认投递模式即 NativeSkill。
    fn global_skills_dir(&self) -> Option<std::path::PathBuf> {
        dirs::home_dir().map(|home| home.join(".jcode").join("skills"))
    }

    /// initial_prompt / append_system_prompt / yolo 不消费：jcode TUI 没有对应的启动面
    /// （见模块头），上报为已丢弃好过启动即崩。
    fn launch_args(&self, input: &LaunchArgsInput<'_>) -> Result<LaunchArgs> {
        let mut args = vec!["--no-update".to_string()];
        let mut unsupported = vec![
            LaunchOption::Prompt,
            LaunchOption::SystemPrompt,
            LaunchOption::Yolo,
            LaunchOption::Verbose,
            LaunchOption::MaxTurns,
        ];
        if Self::pins_anthropic_api(input.provider) {
            if input.runtime == LaunchRuntime::Ssh {
                // SSH 启动面未开放（injection_profile），只裸启动
                unsupported.push(LaunchOption::ProviderSelection);
            } else {
                push_flag(&mut args, "--provider", "anthropic-api");
            }
        }
        if let Some(resume_id) = input.resume_id.and_then(nonblank) {
            push_flag(&mut args, "--resume", resume_id);
        }
        push_model(&mut args, input);
        args.extend(extra_args_from_options(input.adapter_options));

        // effort → jcode 推理档位 env（六档取值与 jcode 档位一一同名）
        let mut env = BTreeMap::new();
        if let Some(effort) = effort_from_options(input.adapter_options) {
            env.insert(JCODE_ANTHROPIC_EFFORT_ENV.to_string(), effort.clone());
            env.insert(JCODE_OPENAI_EFFORT_ENV.to_string(), effort);
        }
        Ok(LaunchArgs {
            args,
            env,
            dropped: input.dropped(&unsupported),
        })
    }

    fn build_command(&self, ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        // MCP 注入（docs/104 → docs/110 批 2）：jcode 启动后实时读取 <项目>/.jcode/mcp.json。
        // ccpanes 内置走 ctl mcp-proxy 的 stdio 包装（任何版本都认 stdio），参数里不带 launchId /
        // 数据目录——代理从本会话继承的 CC_PANES_LAUNCH_ID / CC_PANES_DATA_DIR 取，同项目并发会话
        // 共用一份文件也不会串身份；共享 MCP 优先原始 stdio 定义。远程 HTTP / SSE（v0.96+，
        // docs/MCP_REMOTE.md）照常写，旧版只会跳过它们。
        let ccpanes = crate::project_mcp::ccpanes_proxy_or_http(ctx);
        if ccpanes == crate::project_mcp::CcpanesEntry::None
            && ctx.wants_ccpanes_mcp()
            && ctx.orchestrator_port.is_some()
        {
            warn!(
                session_id = %ctx.session_id,
                "jcode: ctl MCP proxy unavailable; ccpanes builtin MCP will not be injected"
            );
        }
        let mcp =
            crate::project_mcp::sync_for_launch(ctx, &crate::project_mcp_dialects::JCODE, &ccpanes);

        let launch = build_launch_args(self, &ctx.session_id, &LaunchArgsInput::local(ctx))?;
        let mut env_inject = mcp.env;
        env_inject.extend(launch.env);

        let (command, args) = ctx.resolve_launch(&self.info.executable, launch.args)?;

        info!(
            session_id = %ctx.session_id,
            command = %command,
            args = ?args,
            "jcode: building command"
        );

        Ok(CliCommandResult {
            command,
            args,
            env_remove: Vec::new(),
            env_inject,
        })
    }
}

#[cfg(test)]
#[path = "jcode_tests.rs"]
mod tests;
