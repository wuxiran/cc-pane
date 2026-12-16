//! Freehand CLI 适配器
//!
//! Freehand 是 Microsoft Research 的编码代理（<https://github.com/microsoft/FreeHand>，
//! PyPI `freehand-ai`，命令 `freehand`）。启动面要点（0.1.3 `freehand --help` + 源码核实，
//! 见 docs/118）：
//! - 交互 TUI：`freehand` 在 cwd 运行。`cli.first_message` 把**第一个不是子命令、不以 `-`
//!   开头**的位置参数当作会话的第一条消息（`freehand "fix the failing test"`），所以
//!   initial_prompt 走位置参数、放在所有 option 之后。以 `-` 开头或恰好等于子命令名
//!   （`login`、`update` …）的 prompt 会被 argparse 当成 option / 子命令，这类 prompt 前面补
//!   一个空格（见 [`freehand_prompt_arg`]）。没登录时 Freehand 先走设置向导并丢掉首条消息。
//! - `--resume <ID 前缀>` 恢复会话（`~/.freehand/sessions/<id>/`）。恢复时 Freehand 对
//!   `--provider/--api-base/--api-key-env` 打印 "Ignored for a resumed session"（provider 绑定在
//!   会话里），所以 resume 时不传这三项；`--model/--effort` 对恢复的会话照样生效。
//! - `--effort {none,low,medium,high,xhigh,max}` 原生 flag，cc-pane 五档（low..max）直接透传。
//!   新会话时 Freehand 会校验当前模型支持的档位，不支持就报错退出（exit 2），提示会写清楚。
//! - Provider：`--provider anthropic`（`ANTHROPIC_API_KEY`，由启动核心的通用 Provider env
//!   注入）/ `openai-responses` / `openai-chat`（Chat Completions，必须同时给 `--api-base` 与
//!   `--model`）。转发地址没有环境变量，只能走 `--api-base`。OpenAI 类型的通用 Provider env
//!   注入的是 `CODEX_API_KEY`（不是 `OPENAI_API_KEY`），所以用 `--api-key-env CODEX_API_KEY`
//!   指过去，密钥绝不进命令行。不配 Provider 时什么都不传，用用户自己 `freehand login` 的账号。
//! - 没有 yolo / 审批层（"commands run with your permissions: Freehand has no sandbox"），
//!   没有 system prompt flag（项目说明来自 AGENTS.md / CLAUDE.md），没有按会话注入 MCP 的
//!   flag（只认全局 `~/.freehand/config.json` 的 `mcp_servers`，v1 不写用户主目录）。
//! - 技能：Freehand 在**已信任**的目录里读 `<git 根 | cwd>/.freehand/skills` 与
//!   `.agents/skills`。CC-Panes 技能经 [`crate::project_skills`] 链接进启动目录的
//!   `.freehand/skills/<name>`（收据 + exclude + 会话租约，与 Grok 的 `.grok/skills` 同一套），
//!   不与 Codex 的 `.agents/skills` 链接互相踩。
//! - 平台：macOS / Linux；Windows 只能 WSL2（Freehand 在原生 Windows 上直接拒绝运行）。

use crate::descriptor::{
    CliDescriptor, EndpointPreference, InstallDescriptor, InstallMethod, ProviderEnvDescriptor,
    GEMINI_API_BASE, SCRIPT, UNIX, WINDOWS,
};
use crate::launch_args::{
    build_launch_args, nonblank, push_flag, push_model, LaunchArgs, LaunchArgsInput, LaunchOption,
    LaunchRuntime,
};
use crate::{
    effort_from_options, extra_args_from_options, CliAdapterContext, CliCommandResult, CliProvider,
    CliToolAdapter, CliToolCapabilities, CliToolInfo,
};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::path::Path;
use tracing::{info, warn};

pub const FREEHAND_EXECUTABLE: &str = "freehand";
/// `$FREEHAND_HOME`（默认 `~/.freehand`）：auth.json、config.json、skills/、sessions/。
pub const FREEHAND_HOME_ENV: &str = "FREEHAND_HOME";
/// OpenAI 类型 Provider 的密钥由通用 Provider env 以这个名字注入（见 provider.rs generated_env）。
const OPENAI_PROVIDER_KEY_ENV: &str = "CODEX_API_KEY";

/// `freehand --help` 列出的子命令（0.1.3）。prompt 恰好等于其中之一时会被当成子命令。
const FREEHAND_SUBCOMMANDS: &[&str] = &[
    "login", "logout", "status", "models", "sessions", "trace", "skills", "mcp", "web", "stats",
    "doctor", "gc", "update", "check",
];

/// 静态知识（docs/124 descriptor 组）。
pub(crate) const DESCRIPTOR: CliDescriptor = CliDescriptor {
    id: "freehand",
    display_name: "Freehand",
    product_name: "Freehand",
    short_name: "Freehand",
    executable: FREEHAND_EXECUTABLE,
    // 「commands run with your permissions: Freehand has no sandbox」
    always_auto_approves: true,
    home: None,
    install: InstallDescriptor {
        // Microsoft Research，PyPI freehand-ai，只支持 macOS / Linux；Windows 只能装进 WSL2，
        // CC-Panes 也只经 WSL 启动它（docs/118）。`freehand update` 按安装它的工具升级。
        homepage: Some("https://github.com/microsoft/FreeHand"),
        methods: &[
            InstallMethod::new(SCRIPT, "curl -LsSf https://raw.githubusercontent.com/microsoft/FreeHand/main/install.sh | sh", UNIX, Some("curl")),
            InstallMethod::new("uv", "uv tool install freehand-ai", UNIX, None),
            InstallMethod::new("pip", "pip install freehand-ai", UNIX, None),
            InstallMethod::new("WSL2", "wsl -e sh -c \"curl -LsSf https://raw.githubusercontent.com/microsoft/FreeHand/main/install.sh | sh\"", WINDOWS, None),
        ],
        npm_package: None,
        pypi_package: Some("freehand-ai"),
        self_update: Some("freehand update"),
        wsl: None,
        missing_hint: Some("Install Freehand with: uv tool install freehand-ai (or pip install freehand-ai, or curl -LsSf https://raw.githubusercontent.com/microsoft/FreeHand/main/install.sh | sh); macOS/Linux, Windows via WSL2 only. Then run: freehand login"),
    },
    provider_env: ProviderEnvDescriptor {
        // 密钥来自 `--api-key-env` 指向的变量（缺省 ANTHROPIC_API_KEY / OPENAI_API_KEY，OpenAI 类
        // 托管时指向 CODEX_API_KEY）；anthropic SDK 还会自己读 ANTHROPIC_AUTH_TOKEN 并同时发两种
        // 认证头。托管启动前清掉继承值，防止用户 shell 里的凭证盖掉 / 混进本次托管 Provider
        // （地址只走 `--api-base`，BASE_URL 一并清掉保持确定性）。
        conflict_vars: &[
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "OPENAI_API_KEY",
            "OPENAI_BASE_URL",
            "CODEX_API_KEY",
        ],
        telemetry_opt_out: &[],
        endpoint: EndpointPreference::ProviderPrimaryCodexWire,
        gemini_base_url_var: GEMINI_API_BASE,
    },
    acp: None,
};

pub struct FreehandAdapter {
    info: CliToolInfo,
    caps: CliToolCapabilities,
}

impl FreehandAdapter {
    pub fn new() -> Self {
        Self {
            info: DESCRIPTOR.tool_info(),
            caps: CliToolCapabilities {
                supports_provider: true,
                // resume id 来源：启动后扫 `$FREEHAND_HOME/sessions/*/session.json`
                // （cc-panes-core freehand_session_service + terminal_service 的扫描线程）
                supports_resume: true,
                // 只认全局 ~/.freehand/config.json 的 mcp_servers，没有按会话注入面（v1 不做）
                supports_mcp: false,
                // 无 system prompt flag；项目说明来自 AGENTS.md / CLAUDE.md
                supports_system_prompt: false,
                supports_workspace: false,
                // hooks.py 是 Freehand 自己的扩展点，本期未接状态跟踪
                supports_project_hooks: false,
                supports_issued_session_id: false,
                // 没有 ACP / RPC 模式（`-p --json` 是 headless 单任务，不是会话协议）
                supports_rpc: false,
                supports_structured_result: false,
                // 没有审批层：本身就是全自动（前端 YOLO_INHERENT_CLI_TOOLS）
                supports_yolo: false,
                supports_orchestrated_launch: false,
                supports_effort_option: true,
                supports_verbose_option: false,
                supports_max_turns_option: false,
                compatible_provider_types: vec![
                    "anthropic".into(),
                    "proxy".into(),
                    "open_ai".into(),
                ],
            },
        }
    }
}

impl Default for FreehandAdapter {
    fn default() -> Self {
        Self::new()
    }
}

/// `$FREEHAND_HOME`，没设时 `~/.freehand`。
pub fn freehand_home() -> Option<std::path::PathBuf> {
    std::env::var_os(FREEHAND_HOME_ENV)
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".freehand")))
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// 初始 prompt 作为位置参数的形态。空白 prompt → None。
///
/// Freehand 的 `first_message` 跳过以 `-` 开头的参数、遇到子命令名就停；这两种 prompt 前面
/// 补一个空格，让它们照样被当成首条消息（argparse 看不到它：`first_message` 先把它摘掉）。
pub fn freehand_prompt_arg(prompt: &str) -> Option<String> {
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('-') || FREEHAND_SUBCOMMANDS.contains(&trimmed) {
        Some(format!(" {trimmed}"))
    } else {
        Some(trimmed.to_string())
    }
}

/// 托管 Provider → `--provider/--api-base/--api-key-env`。密钥只经环境变量。
fn push_provider_args(
    args: &mut Vec<String>,
    provider: &CliProvider,
    model: Option<&str>,
) -> Result<()> {
    let base_url = nonempty(provider.base_url.as_deref());
    match provider.provider_type.as_str() {
        "anthropic" | "proxy" => {
            args.push("--provider".to_string());
            args.push("anthropic".to_string());
            if let Some(base_url) = base_url {
                args.push("--api-base".to_string());
                args.push(base_url.to_string());
            }
        }
        "open_ai" => {
            let has_key = nonempty(provider.api_key.as_deref()).is_some();
            // 登录账号（既没密钥也没地址）：让 Freehand 用它自己的 ChatGPT 登录
            if !has_key && base_url.is_none() {
                return Ok(());
            }
            let chat = provider
                .codex_wire_api
                .as_deref()
                .is_some_and(|wire| wire.trim().eq_ignore_ascii_case("chat"));
            if chat {
                if base_url.is_none() || model.is_none() {
                    return Err(anyhow!(
                        "Freehand needs both an API base URL and a model for Chat Completions providers ('{}'); pick a model in the launch profile",
                        provider.name
                    ));
                }
                args.push("--provider".to_string());
                args.push("openai-chat".to_string());
            } else {
                args.push("--provider".to_string());
                args.push("openai-responses".to_string());
            }
            if let Some(base_url) = base_url {
                args.push("--api-base".to_string());
                args.push(base_url.to_string());
            }
            if has_key {
                args.push("--api-key-env".to_string());
                args.push(OPENAI_PROVIDER_KEY_ENV.to_string());
            }
        }
        unsupported => {
            return Err(anyhow!(
                "CC-Panes Provider type '{unsupported}' is not supported by Freehand; use Freehand's own login instead"
            ));
        }
    }
    Ok(())
}

impl FreehandAdapter {
    /// 把挂载根里的技能链接进启动目录的 `.freehand/skills/<name>`（与 Codex 同一套收据 /
    /// exclude / 会话租约）。会话结束由终端服务的 `project_skills::release_session` 收掉。
    fn link_project_skills(ctx: &CliAdapterContext) {
        if ctx
            .skill_mount_paths
            .iter()
            .all(|path| path.trim().is_empty())
        {
            return;
        }
        let root = ctx.launch_dir().trim().to_string();
        if root.is_empty() {
            return;
        }
        let outcome = crate::project_skills::sync_for_launch(
            "freehand",
            &ctx.data_dir,
            &ctx.session_id,
            Path::new(&root),
            &ctx.skill_mount_paths,
        );
        if !outcome.skipped.is_empty() {
            warn!(
                session_id = %ctx.session_id,
                skipped = ?outcome.skipped,
                "freehand: some CC-Panes skills were not linked into the project (user content / tracked / unsafe name)"
            );
        }
    }
}

fn parse_freehand_user_mcp(content: &str) -> Result<Vec<crate::discovery::UserMcpServer>, String> {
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

impl CliToolAdapter for FreehandAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        &self.caps
    }

    /// `$FREEHAND_HOME/skills`（默认 `~/.freehand/skills`；0.1.3 `freehand skills` 实测）。
    fn user_skills_dir(&self) -> Option<std::path::PathBuf> {
        freehand_home().map(|home| home.join("skills"))
    }

    /// 只在用户信任过的目录里读：git 根与 cwd 的这两处（0.1.3 `session.skill_dirs`）。
    fn project_skill_roots(&self) -> &'static [&'static str] {
        &[".agents/skills", ".freehand/skills"]
    }

    /// `$FREEHAND_HOME/config.json` 的 `mcp_servers`（0.1.3 `mcp.py`，`freehand mcp list` 实测）。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        crate::discovery::UserMcpConfig::at(
            freehand_home().map(|home| home.join("config.json")),
            parse_freehand_user_mcp,
        )
    }

    /// 没有发号参数，也不在标题里报 id。WSL 会话在发行版的 `~/.freehand` 下，不采集（docs/118）。
    fn resume_id_strategy(&self) -> crate::ResumeIdStrategy {
        crate::ResumeIdStrategy::DirectoryScan(crate::SessionScan {
            store: crate::SessionStore::FreehandSessions,
            runtimes: crate::ResumeIdRuntimes::LOCAL,
        })
    }

    /// docs/118：当前代码的真实注入面。
    /// - MCP：无（Freehand 只认全局 `~/.freehand/config.json`，没有按会话 / 项目级入口）。
    /// - 技能：链接进启动目录 `.freehand/skills`（Freehand 只在已信任目录里读它）。
    /// - WSL 只裸启动（不经 adapter 链接技能）；SSH 启动面未验证，不开放。
    fn injection_profile(&self) -> crate::InjectionProfile {
        use crate::injection_profile::*;
        InjectionProfile {
            mcp: McpInjection::none(),
            skills: SkillsInjection {
                mount: SkillMount::ProjectFile,
                prompt_fallback: false,
                native_sources: vec![],
            },
            runtimes: InjectionRuntimes {
                wsl: RuntimeInjection::launch_only(),
                ssh: RuntimeInjection::unavailable(),
            },
        }
    }

    /// 用户级技能目录 `$FREEHAND_HOME/skills`（`<name>/SKILL.md`，Agent Skills 格式）。
    fn global_skills_dir(&self) -> Option<std::path::PathBuf> {
        freehand_home().map(|home| home.join("skills"))
    }

    /// 顺序：resume / provider → model → effort → extraArgs → 位置参数 prompt（必须最后）。
    /// append_system_prompt / yolo / MCP 没有对应的启动面（见模块头）。
    fn launch_args(&self, input: &LaunchArgsInput<'_>) -> Result<LaunchArgs> {
        let mut args = Vec::new();
        let mut unsupported = vec![
            LaunchOption::SystemPrompt,
            LaunchOption::Yolo,
            LaunchOption::Verbose,
            LaunchOption::MaxTurns,
        ];
        let model = input.model_id();
        if let Some(resume_id) = input.resume_id.and_then(nonblank) {
            // provider 绑定在会话里，恢复时 Freehand 忽略 provider 三项（只打印提示），不传
            push_flag(&mut args, "--resume", resume_id);
        } else if input.runtime == LaunchRuntime::Ssh {
            // SSH 启动面未开放（injection_profile），只裸启动
            unsupported.push(LaunchOption::ProviderSelection);
        } else if let Some(provider) = input.provider {
            push_provider_args(&mut args, provider, model)?;
        }
        push_model(&mut args, input);
        if let Some(effort) = effort_from_options(input.adapter_options) {
            push_flag(&mut args, "--effort", effort);
        }
        args.extend(extra_args_from_options(input.adapter_options));
        args.extend(input.initial_prompt.and_then(freehand_prompt_arg));
        Ok(LaunchArgs {
            args,
            env: Default::default(),
            dropped: input.dropped(&unsupported),
        })
    }

    fn build_command(&self, ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        // Freehand 自己在原生 Windows 上直接拒绝运行（需要 POSIX bash）。本机启动走到这里时
        // 给出明确报错；WSL 运行时不经本函数（见 terminal_service/wsl_codex.rs）。
        if cfg!(windows) {
            return Err(anyhow!(
                "Freehand does not run natively on Windows; launch it with the WSL runtime instead"
            ));
        }
        Self::link_project_skills(ctx);

        let args = build_launch_args(self, &ctx.session_id, &LaunchArgsInput::local(ctx))?.args;
        let (command, args) = ctx.resolve_launch(FREEHAND_EXECUTABLE, args)?;

        info!(
            session_id = %ctx.session_id,
            command = %command,
            args = ?crate::redact_args_for_log(&args),
            "freehand: building command"
        );

        Ok(CliCommandResult {
            command,
            args,
            env_remove: Vec::new(),
            env_inject: HashMap::new(),
        })
    }
}

// 本机启动在 Windows 上一律报错（见 build_command），这些用例只在 macOS / Linux 上有意义。
#[cfg(all(test, not(windows)))]
#[path = "freehand_tests.rs"]
mod tests;
