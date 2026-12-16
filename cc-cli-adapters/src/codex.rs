//! Codex CLI 适配器

use crate::descriptor::{
    AcpDescriptor, AcpProgram, CliDescriptor, EndpointPreference, HomeDescriptor,
    InstallDescriptor, InstallMethod, ProviderEnvDescriptor, WslInstall, ANY_OS, GEMINI_API_BASE,
    MAC,
};
use crate::launch_args::{
    build_launch_args, push_flag, push_model, LaunchArgs, LaunchArgsInput, LaunchOption,
    LaunchRuntime,
};
use crate::{
    build_guarded_hook_command, is_guarded_hook_command, resolve_executable, CcPaneEvent,
    CliAdapterContext, CliCommandResult, CliToolAdapter, CliToolCapabilities, CliToolInfo,
    HookCommandShell, NativeHookBinding, ProjectHookDefinition, ProjectHookStatus, ToolKind,
    ToolMatcher,
};
use anyhow::{anyhow, Context, Result};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{env, fs};
use toml_edit::{DocumentMut, Item};
use tracing::{info, warn};

const HOOK_BINARY_NAME: &str = "cc-panes-cli-hook";
const LEGACY_HOOK_BINARY_NAME: &str = "cc-panes-hook";
/// 隐私 → 关遥测（Codex 的 `analytics.enabled`，没有环境变量形式）。
pub const CODEX_ANALYTICS_OFF: &str = "analytics.enabled=false";
const TOOL_UNSUPPORTED_ON_WINDOWS: &str = "Codex project hooks are not supported on Windows.";
const DOT_CODEX_FILE_CONFLICT: &str =
    "Project root contains a file named .codex, so Codex project hooks cannot be configured.";
const CC_PANE_EVENT_UNSUPPORTED: &str =
    "Codex CLI does not expose this hook event yet. Only SessionStart and PostToolUse are usable.";
const CCPANES_CODEX_API_KEY_ENV: &str = "CCPANES_CODEX_API_KEY";
/// YOLO trust 条目的归属标记（行内注释）。改动它会让既有标记失联——
/// cleanup 按 contains 匹配，只能追加变体、不能改写。
const CCPANES_TRUST_MARKER: &str = "managed by cc-panes";

struct HookDef {
    name: &'static str,
    subcommand: &'static str,
    event: &'static str,
    matcher: &'static str,
    timeout: u32,
    label: &'static str,
    supported: bool,
    reason: Option<&'static str>,
    /// 用户没设置过时是否写入。新增事件必须是 `false`：hooks.json 一变，Codex 就停在
    /// 「Hooks need review」等人确认，无人值守的派工会卡死（0.177.4 实测）。
    default_enabled: bool,
}

const HOOK_DEFS: &[HookDef] = &[
    HookDef {
        name: "session-inject",
        subcommand: "session-init",
        event: "SessionStart",
        matcher: "startup|resume",
        timeout: 10,
        label: "Context Inject",
        supported: true,
        reason: None,
        default_enabled: true,
    },
    HookDef {
        name: "plan-archive",
        subcommand: "tool-after",
        event: "PostToolUse",
        matcher: "Bash",
        timeout: 5,
        // 0.12.22：翻开 PostToolUse。payload 经 /api/hook-event 进 orchestrator，
        // 重负载命令台账靠它记录 Bash 命令（Codex 没有 PreToolUse，时长由采样器补）。
        label: "Tool After",
        supported: true,
        reason: None,
        default_enabled: true,
    },
    // 可选：开始 / 结束平时由 Codex 自报的终端状态给出（`terminal_state`），
    // 这两个 hook 只多带 prompt 与回复原文。
    HookDef {
        name: "prompt-submit",
        subcommand: "prompt-before",
        event: "UserPromptSubmit",
        matcher: "",
        timeout: 5,
        label: "Prompt Submit",
        supported: true,
        reason: None,
        default_enabled: false,
    },
    HookDef {
        name: "turn-end",
        subcommand: "turn-end",
        event: "Stop",
        matcher: "",
        timeout: 5,
        label: "Turn End",
        supported: true,
        reason: None,
        default_enabled: false,
    },
];

/// 静态知识（docs/124 descriptor 组）。
pub(crate) const DESCRIPTOR: CliDescriptor = CliDescriptor {
    id: "codex",
    display_name: "Codex CLI",
    product_name: "Codex",
    short_name: "Codex",
    executable: "codex",
    always_auto_approves: false,
    home: Some(HomeDescriptor {
        dir_env_var: "CODEX_HOME",
        default_rel_home: ".codex",
        data_subdir: None,
        transcript_subdir: Some("sessions"),
        shared: &[
            "config.toml",
            "AGENTS.md",
            "AGENTS.override.md",
            "skills",
            "prompts",
            "rules",
        ],
        isolated: &[
            "auth.json",
            "sessions",
            "archived_sessions",
            "history.jsonl",
            "session_index.jsonl",
            "memories",
        ],
        isolation_env: None,
    }),
    install: InstallDescriptor {
        homepage: Some("https://github.com/openai/codex"),
        methods: &[
            InstallMethod::new("npm", "npm install -g @openai/codex", ANY_OS, Some("npm")),
            InstallMethod::new("Homebrew", "brew install --cask codex", MAC, Some("brew")),
        ],
        npm_package: Some("@openai/codex"),
        pypi_package: None,
        self_update: None,
        wsl: Some(WslInstall::Npm),
        missing_hint: None,
    },
    provider_env: ProviderEnvDescriptor {
        conflict_vars: &[
            "CODEX_API_KEY",
            "OPENAI_API_KEY",
            "OPENAI_BASE_URL",
            "CCPANES_CODEX_API_KEY",
        ],
        // 没有环境变量，只有 config 的 `analytics.enabled`，由适配器追加 `-c`。
        telemetry_opt_out: &[],
        endpoint: EndpointPreference::CodexWire,
        gemini_base_url_var: GEMINI_API_BASE,
    },
    // 走 ACP 桥；引擎列表里默认的「Codex」是原生 App Server（core 的 `acp_engine`）。
    acp: Some(AcpDescriptor {
        label: "Codex (ACP)",
        program: AcpProgram::Npx("@agentclientprotocol/codex-acp@2.2.2"),
        args: &[],
        requirement: "npm (npx) + logged-in Codex CLI",
        env: &[],
        registry_id: Some("codex-acp"),
    }),
};

pub struct CodexAdapter {
    info: CliToolInfo,
    caps: CliToolCapabilities,
}

impl CodexAdapter {
    pub fn new() -> Self {
        Self {
            info: DESCRIPTOR.tool_info(),
            caps: CliToolCapabilities {
                supports_provider: true,
                supports_resume: true,
                supports_mcp: true,
                supports_system_prompt: true,
                supports_workspace: true,
                supports_project_hooks: true,
                supports_issued_session_id: false,
                supports_rpc: false,
                supports_structured_result: false,
                supports_yolo: true,
                supports_orchestrated_launch: true,
                // effort → `-c model_reasoning_effort`；codex 无 verbose/maxTurns 对应项
                supports_effort_option: true,
                supports_verbose_option: false,
                supports_max_turns_option: false,
                compatible_provider_types: vec!["open_ai".into()],
            },
        }
    }

    fn is_simple_toml_key_segment(segment: &str) -> bool {
        !segment.is_empty()
            && segment
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    }

    fn format_toml_key_segment_for_cli(segment: &str) -> String {
        if Self::is_simple_toml_key_segment(segment) {
            segment.to_string()
        } else {
            serde_json::to_string(segment).unwrap_or_else(|_| {
                format!("\"{}\"", segment.replace('\\', "\\\\").replace('"', "\\\""))
            })
        }
    }

    fn format_toml_string_for_cli(value: &str) -> String {
        serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
    }

    /// Codex `model_provider` id that CC-Panes registers for a selected Provider.
    pub fn codex_provider_id(provider_id: &str) -> String {
        let suffix = provider_id
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                    ch
                } else {
                    '_'
                }
            })
            .collect::<String>();
        let suffix = suffix.trim_matches('_');
        if suffix.is_empty() {
            "ccpanes_selected".to_string()
        } else {
            format!("ccpanes_{suffix}")
        }
    }

    /// Apply the selected CC-Panes OpenAI provider as Codex per-launch config.
    ///
    /// `CODEX_API_KEY` and `OPENAI_BASE_URL` alone do not select a custom Codex
    /// model provider when `config.toml` already declares `model_provider`.
    /// These overrides make the launch deterministic while keeping the API key
    /// in the process environment rather than in command-line arguments.
    pub fn push_provider_overrides(
        args: &mut Vec<String>,
        env_inject: &mut HashMap<String, String>,
        provider: Option<&crate::CliProvider>,
    ) {
        // 隐私 → 关遥测：Codex 没有环境变量，只有 config 的 `analytics.enabled`。放在最前面，
        // 用户在原生配置里显式写的同名键排在后面，后者优先。
        if provider.is_some_and(|provider| provider.disable_telemetry) {
            args.push("-c".to_string());
            args.push(CODEX_ANALYTICS_OFF.to_string());
        }
        let Some(provider) = provider.filter(|provider| provider.provider_type == "open_ai") else {
            return;
        };
        // 登录账号（没有密钥也没有接口地址）：让 Codex 用它自己的登录（账号目录经
        // `CODEX_HOME` 环境变量指过去）。此时再声明一个自定义 model_provider 只会得到一个
        // 既没地址也没密钥的空供应商。
        let has_value = |value: &Option<String>| {
            value
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        };
        if !has_value(&provider.base_url) && !has_value(&provider.api_key) {
            return;
        }

        let provider_id = Self::codex_provider_id(&provider.id);
        let provider_key = Self::format_toml_key_segment_for_cli(&provider_id);
        let mut push = |value: String| {
            args.push("-c".to_string());
            args.push(value);
        };

        push(format!(
            "model_provider={}",
            Self::format_toml_string_for_cli(&provider_id)
        ));
        push(format!(
            "model_providers.{provider_key}.name={}",
            Self::format_toml_string_for_cli(&provider.name)
        ));
        if let Some(base_url) = provider
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            push(format!(
                "model_providers.{provider_key}.base_url={}",
                Self::format_toml_string_for_cli(base_url)
            ));
        }
        if let Some(api_key) = provider
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            env_inject.insert(CCPANES_CODEX_API_KEY_ENV.to_string(), api_key.to_string());
            push(format!(
                "model_providers.{provider_key}.env_key={}",
                Self::format_toml_string_for_cli(CCPANES_CODEX_API_KEY_ENV)
            ));
        }
        // wire_api 可由 Provider 覆盖（issue #46）：只支持 /chat/completions 的中转
        // 需要显式设为 chat；缺省仍是官方 OpenAI / 主流中转使用的 responses。
        let wire_api = provider
            .codex_wire_api
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("responses");
        push(format!(
            "model_providers.{provider_key}.wire_api={}",
            Self::format_toml_string_for_cli(wire_api)
        ));
    }

    fn push_mcp_url_override(args: &mut Vec<String>, name: &str, url: &str) {
        args.push("-c".to_string());
        args.push(format!(
            "mcp_servers.{}.url={}",
            Self::format_toml_key_segment_for_cli(name),
            Self::format_toml_string_for_cli(url)
        ));
    }

    fn push_mcp_stdio_override(
        args: &mut Vec<String>,
        name: &str,
        invocation: &crate::McpProxyInvocation,
    ) {
        let key = Self::format_toml_key_segment_for_cli(name);
        args.push("-c".to_string());
        args.push(format!(
            "mcp_servers.{key}.command={}",
            Self::format_toml_string_for_cli(&invocation.command)
        ));
        let values = invocation
            .args
            .iter()
            .cloned()
            .map(toml::Value::String)
            .collect();
        args.push("-c".to_string());
        args.push(format!(
            "mcp_servers.{key}.args={}",
            toml::Value::Array(values)
        ));
    }

    fn push_mcp_enabled_override(args: &mut Vec<String>, name: &str, enabled: bool) {
        args.push("-c".to_string());
        args.push(format!(
            "mcp_servers.{}.enabled={}",
            Self::format_toml_key_segment_for_cli(name),
            enabled
        ));
    }

    fn push_ccpanes_enabled_tools_override(args: &mut Vec<String>) {
        args.push("-c".to_string());
        args.push(crate::ccpanes_enabled_tools_override());
    }

    fn push_ccpanes_auto_approve_override(args: &mut Vec<String>, yolo_mode: bool) {
        if yolo_mode {
            args.push("-c".to_string());
            args.push(crate::CCPANES_TOOLS_AUTO_APPROVE_OVERRIDE.to_string());
        }
    }

    fn push_developer_instructions_override(args: &mut Vec<String>, prompt: &str) {
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return;
        }
        args.push("-c".to_string());
        args.push(format!(
            "developer_instructions={}",
            Self::format_toml_string_for_cli(prompt)
        ));
    }

    fn push_yolo_mode_arg(args: &mut Vec<String>) {
        args.push("--dangerously-bypass-approvals-and-sandbox".to_string());
    }

    /// 技能挂载（docs/110 §7 #1）：codex 0.169.0 只从 `~/.codex/skills` 与项目
    /// `.agents/skills`（git 仓库内从 cwd 向上到仓库根；非仓库只看 cwd）发现技能，
    /// `-c skills.config=[{path=...}]` 指向别处的目录实测不进技能清单。所以把每个技能
    /// 链接进 Codex 启动目录的 `.agents/skills/<name>`（收据 + 精确 exclude + 会话租约，
    /// 见 [`crate::project_skills`]），会话结束由终端服务调 `project_skills::release_session`。
    fn link_project_skills(ctx: &CliAdapterContext) {
        if ctx
            .skill_mount_paths
            .iter()
            .all(|path| path.trim().is_empty())
        {
            return;
        }
        let root = Self::skill_link_root(ctx);
        let outcome = crate::project_skills::sync_for_launch(
            "codex",
            &ctx.data_dir,
            &ctx.session_id,
            Path::new(&root),
            &ctx.skill_mount_paths,
        );
        if !outcome.skipped.is_empty() {
            warn!(
                session_id = %ctx.session_id,
                skipped = ?outcome.skipped,
                "codex: some CC-Panes skills were not linked into the project (user content / tracked / unsafe name)"
            );
        }
    }

    /// Codex 的启动目录：fork 时是 `-C` 的目录，否则与终端服务的 cwd 兜底一致
    /// （工作空间路径优先，其次项目路径）。
    fn skill_link_root(ctx: &CliAdapterContext) -> String {
        let fork_cwd = ctx
            .adapter_options
            .get("forkCwd")
            .and_then(serde_json::Value::as_str)
            .filter(|_| {
                crate::fork_source(&ctx.adapter_options, ctx.resume_id.as_deref())
                    .is_ok_and(|source| source.is_some())
            });
        fork_cwd
            .or(ctx.workspace_path.as_deref())
            .unwrap_or(&ctx.project_path)
            .trim()
            .to_string()
    }

    /// 注入 `tui.terminal_title`：让 Codex 把会话 thread-id 写进终端标题（OSC 序列），
    /// CC-Panes 从 PTY 输出中解析它获得确定性 resume id（替代扫目录猜测）。
    /// 保留默认观感项（activity + project），thread-id 追加在末尾。
    /// 注意：`-c` 是整体覆盖，会暂时盖掉用户自定义的 terminal_title items，
    /// 仅影响 CC-Panes 启动的会话的窗口标题显示。
    pub(crate) fn push_terminal_title_override(args: &mut Vec<String>) {
        args.push("-c".to_string());
        args.push(r#"tui.terminal_title=["activity","project","thread-id"]"#.to_string());
    }

    /// `adapterOptions.screenMode` → Codex TUI 模式。缺省 / 非法值 → `fullscreen`；
    /// `inherit` = 不注入（尊重用户全局 `[tui] fullscreen_transcript` 配置）。
    fn screen_mode_from_options(options: &HashMap<String, serde_json::Value>) -> String {
        options
            .get("screenMode")
            .and_then(serde_json::Value::as_str)
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| matches!(value.as_str(), "fullscreen" | "scrollback" | "inherit"))
            .unwrap_or_else(|| "fullscreen".to_string())
    }

    /// 注入 `tui.fullscreen_transcript`（0.158 PTY 实测：`true` 进 alt-screen 并开
    /// 鼠标上报，`false` 走 inline + 终端 scrollback）。托管会话默认 fullscreen，
    /// 与 Grok 一致。`-c` 逐进程生效、不写回用户 config.toml；不认识该键的旧版
    /// Codex 会忽略它。
    pub fn push_screen_mode_override(
        args: &mut Vec<String>,
        options: &HashMap<String, serde_json::Value>,
    ) {
        let fullscreen = match Self::screen_mode_from_options(options).as_str() {
            "inherit" => return,
            "scrollback" => false,
            _ => true,
        };
        args.push("-c".to_string());
        args.push(format!("tui.fullscreen_transcript={fullscreen}"));
    }

    /// 轻量 / 低配覆盖（docs/107 P2）。开关由 CC-Panes 的 `[performance]` 设置经
    /// adapter options 下发（`codexLightweight` / `codexLowSpecMode`），缺键 = 不注入：
    /// 让 orchestrator 等绕过设置合并的调用方保持 Codex 原生行为。
    ///
    /// - 轻量：`tui.animations=false` + `tui.auto_recap=false`——TUI 动画是 30 窗格
    ///   并开时最稠密的重绘来源，auto recap 则是空闲时的额外模型调用。
    /// - 低配：`agents.max_concurrent_threads_per_session=2`，压住子 agent 并发。
    ///
    /// **刻意不发 `shell_environment_policy.set.*`**：Codex 默认 `inherit="all"`，
    /// CC-Panes 注入进 PTY 的 CARGO_BUILD_JOBS 等并行度环境自然进 shell 工具；
    /// 用 `-c` 再写一遍会在用户 config.toml 已改 policy 时产生两套真相。
    pub fn push_tui_perf_overrides(
        args: &mut Vec<String>,
        options: &HashMap<String, serde_json::Value>,
    ) {
        let flag = |key: &str| {
            options
                .get(key)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
        };
        if flag(crate::CODEX_LIGHTWEIGHT_OPTION) {
            args.push("-c".to_string());
            args.push("tui.animations=false".to_string());
            args.push("-c".to_string());
            args.push("tui.auto_recap=false".to_string());
        }
        if flag(crate::CODEX_LOW_SPEC_OPTION) {
            args.push("-c".to_string());
            args.push("agents.max_concurrent_threads_per_session=2".to_string());
        }
    }

    fn push_mcp_overrides(&self, args: &mut Vec<String>, ctx: &CliAdapterContext) {
        let proxy = ctx
            .wants_ccpanes_mcp()
            .then(|| crate::mcp_proxy_invocation(ctx))
            .flatten();
        if !ctx.wants_ccpanes_mcp() {
            // 启动档只关 ccpanes：显式禁用残留的全局 ccpanes 段，共享 / 工作空间层照常注入
            Self::push_mcp_enabled_override(args, "ccpanes", false);
        } else if let Some(invocation) = proxy.as_ref() {
            Self::push_mcp_stdio_override(args, "ccpanes", invocation);
            Self::push_mcp_enabled_override(args, "ccpanes", true);
            Self::push_ccpanes_enabled_tools_override(args);
            Self::push_ccpanes_auto_approve_override(args, ctx.yolo_mode);
        } else if let (Some(port), Some(token)) =
            (ctx.orchestrator_port, ctx.orchestrator_token.as_ref())
        {
            let mut url = format!("http://127.0.0.1:{}/mcp?token={}", port, token);
            if let Some(launch_id) = ctx.launch_id.as_deref() {
                url.push_str("&launchId=");
                url.push_str(launch_id);
            }
            // token 通过 url 的 ?token= 传（orchestrator 鉴权中间件认 query token）。
            // 不再注入 bearer_token_env_var：Codex 的 dotted -c 只覆盖 .url，覆盖不掉
            // 全局 config.toml 里旧的 .bearer_token_env_var，缺 CC_PANES_API_TOKEN 环境
            // 变量时会启动失败（见 docs/18）。去掉对环境变量的依赖。
            Self::push_mcp_url_override(args, "ccpanes", &url);
            Self::push_mcp_enabled_override(args, "ccpanes", true);
            Self::push_ccpanes_enabled_tools_override(args);
            Self::push_ccpanes_auto_approve_override(args, ctx.yolo_mode);
        }

        // 工作空间层 + 项目覆盖层（docs/98）先于 shared 写入：同名时 shared 的 URL 后写覆盖。
        let mut workspace_injected = 0usize;
        for (name, config) in ctx.allowed_workspace_mcp_servers() {
            if name == "ccpanes"
                || ctx.shared_mcp_urls.contains_key(name)
                || ctx.hub_covered_mcp_servers.contains(name)
            {
                continue;
            }
            if Self::push_mcp_json_override(args, name, config) {
                workspace_injected += 1;
            }
        }

        for (name, url) in &ctx.shared_mcp_urls {
            Self::push_mcp_url_override(args, name, url);
            if let Some(remote) = ctx.shared_mcp_remote.get(name) {
                if !remote.headers.is_empty() {
                    let headers = remote
                        .headers
                        .iter()
                        .map(|(key, value)| {
                            format!(
                                "{} = {}",
                                Self::format_toml_string_for_cli(key),
                                Self::format_toml_string_for_cli(value)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    args.push("-c".to_string());
                    args.push(format!(
                        "mcp_servers.{}.http_headers={{ {} }}",
                        Self::format_toml_key_segment_for_cli(name),
                        headers
                    ));
                }
            }
        }

        if !ctx.hub_covered_mcp_servers.is_empty() {
            for name in Self::hub_covered_names_to_disable(
                &ctx.hub_covered_mcp_servers,
                &Self::configured_mcp_server_names(ctx),
            ) {
                Self::push_mcp_enabled_override(args, &name, false);
            }
        }

        info!(
            session_id = %ctx.session_id,
            shared_mcp = ctx.shared_mcp_urls.len(),
            workspace_mcp = workspace_injected,
            ccpanes_mode = if proxy.is_some() { "stdio-proxy" } else { "http" },
            "codex: MCP configured via per-launch CLI overrides"
        );
    }

    /// Expand one Claude-shaped `mcpServers` entry into `-c mcp_servers.<name>.*` overrides.
    /// Returns false (and pushes nothing) when the entry has neither a command nor a url.
    pub(crate) fn push_mcp_json_override(
        args: &mut Vec<String>,
        name: &str,
        config: &serde_json::Value,
    ) -> bool {
        let key = Self::format_toml_key_segment_for_cli(name);
        if let Some(url) = config.get("url").and_then(serde_json::Value::as_str) {
            if !url.trim().is_empty() {
                Self::push_mcp_url_override(args, name, url);
                Self::push_mcp_enabled_override(args, name, true);
                return true;
            }
        }
        let Some(command) = config
            .get("command")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return false;
        };
        args.push("-c".to_string());
        args.push(format!(
            "mcp_servers.{key}.command={}",
            Self::format_toml_string_for_cli(command)
        ));
        let arg_values = config
            .get("args")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(|s| toml::Value::String(s.to_string())))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        args.push("-c".to_string());
        args.push(format!(
            "mcp_servers.{key}.args={}",
            toml::Value::Array(arg_values)
        ));
        if let Some(env) = config.get("env").and_then(serde_json::Value::as_object) {
            let pairs = env
                .iter()
                .filter_map(|(k, v)| {
                    v.as_str().map(|value| {
                        format!(
                            "{} = {}",
                            Self::format_toml_key_segment_for_cli(k),
                            Self::format_toml_string_for_cli(value)
                        )
                    })
                })
                .collect::<Vec<_>>();
            if !pairs.is_empty() {
                args.push("-c".to_string());
                args.push(format!("mcp_servers.{key}.env={{{}}}", pairs.join(", ")));
            }
        }
        Self::push_mcp_enabled_override(args, name, true);
        true
    }

    fn configured_mcp_server_names_from_config_path(path: &Path) -> BTreeSet<String> {
        let Ok(content) = fs::read_to_string(path) else {
            return BTreeSet::new();
        };
        let Ok(root) = content.parse::<toml::Value>() else {
            return BTreeSet::new();
        };
        root.get("mcp_servers")
            .and_then(toml::Value::as_table)
            .map(|servers| servers.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// hub 覆盖的服务器里，用户 config.toml 自己也配了的那些要显式禁用，否则同一组工具
    /// 会和 `ccpanes-hub` 并排加载两次（docs/113）。只禁真实存在的段：对不存在的名字写
    /// `enabled=false` 会凭空造出一个缺 command/url 的表，Codex 启动时报错。
    fn hub_covered_names_to_disable(
        covered: &[String],
        configured: &BTreeSet<String>,
    ) -> Vec<String> {
        covered
            .iter()
            .filter(|name| configured.contains(*name))
            .cloned()
            .collect()
    }

    fn configured_mcp_server_names(ctx: &CliAdapterContext) -> BTreeSet<String> {
        // 用这次会话实际的 CODEX_HOME（登录账号目录，或用户自定义的 CODEX_HOME 环境变量），
        // 而非硬编码 ~/.codex，确保禁用列表枚举的是 Codex 实际加载的 config。
        let Some(home) = Self::codex_home(ctx) else {
            return BTreeSet::new();
        };
        Self::configured_mcp_server_names_from_config_path(&home.join("config.toml"))
    }

    /// 这次会话的 `CODEX_HOME`——全适配器只有这一个出处。
    ///
    /// 会话用了登录账号时是账号目录（子进程的 `CODEX_HOME` 环境变量也由供应商解析层设成
    /// 同一个目录）；否则是 CC-Panes 进程环境里的 `CODEX_HOME` 或 `~/.codex`。适配器自己
    /// 从不往子进程环境里写 `CODEX_HOME`，所以不会出现两个互相覆盖的值。
    fn codex_home(ctx: &CliAdapterContext) -> Option<PathBuf> {
        ctx.login_account_dir().or_else(Self::real_codex_home)
    }

    /// 没有登录账号时的 `CODEX_HOME`（进程环境或 `~/.codex`）。只用于与会话无关的一次性迁移。
    fn real_codex_home() -> Option<PathBuf> {
        env::var_os("CODEX_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|home| home.join(".codex")))
    }

    fn prewrite_trusted_projects_at(
        path: &Path,
        trust_keys: &[String],
        yolo_mode: bool,
        data_dir: Option<&Path>,
    ) -> Result<bool> {
        if !yolo_mode {
            return Ok(false);
        }

        let trust_keys = trust_keys
            .iter()
            .map(String::as_str)
            .filter(|key| !key.is_empty())
            .collect::<BTreeSet<_>>();
        if trust_keys.is_empty() {
            return Ok(false);
        }

        use std::sync::{Mutex, OnceLock};
        static TRUST_CONFIG_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let _guard = TRUST_CONFIG_WRITE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .map_err(|_| anyhow!("Codex trust config write lock is poisoned"))?;

        let content = if path.is_file() {
            fs::read_to_string(path)
                .with_context(|| format!("failed to read Codex config {}", path.display()))?
        } else {
            String::new()
        };
        let mut document = if content.trim().is_empty() {
            DocumentMut::new()
        } else {
            content
                .parse::<DocumentMut>()
                .with_context(|| format!("failed to parse Codex config {}", path.display()))?
        };
        if !Self::merge_trusted_projects(&mut document, path, &trust_keys)? {
            return Ok(false);
        }
        // 首次改动前留底：trust 是持久改变用户安全边界的写入，对齐
        // stale MCP 迁移路径的备份纪律（.bak 已存在则不覆盖——保留最早状态）
        if !content.trim().is_empty() {
            let backup_path = Self::sibling_path_with_suffix(path, ".bak");
            crate::config_backup::back_up_once(path, &backup_path, data_dir)?;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!(
                    "failed to create Codex config directory {}",
                    parent.display()
                )
            })?;
        }
        Self::write_file_via_temp_rename(path, &document.to_string())?;
        Ok(true)
    }

    fn merge_trusted_projects(
        document: &mut DocumentMut,
        path: &Path,
        trust_keys: &BTreeSet<&str>,
    ) -> Result<bool> {
        let projects_item = document.entry("projects").or_insert_with(|| {
            let mut table = toml_edit::Table::new();
            table.set_implicit(true);
            Item::Table(table)
        });
        let projects_are_inline = projects_item.is_inline_table();
        let projects = projects_item.as_table_like_mut().ok_or_else(|| {
            anyhow!(
                "Codex config {} has a non-table projects entry",
                path.display()
            )
        })?;

        let mut changed = false;
        for trust_key in trust_keys {
            if let Some(project) = projects.get_mut(trust_key) {
                let project_is_inline = project.is_inline_table();
                let project = project.as_table_like_mut().ok_or_else(|| {
                    anyhow!(
                        "Codex config {} has a non-table project entry for {trust_key}",
                        path.display()
                    )
                })?;
                // An existing value, including explicit `untrusted`, is a user decision.
                if !project.contains_key("trust_level") {
                    project.insert("trust_level", Self::trusted_value(project_is_inline));
                    changed = true;
                }
                continue;
            }

            let project = Self::new_trusted_project_item(projects_are_inline);
            projects.insert(trust_key, project);
            changed = true;
        }
        Ok(changed)
    }

    /// CC-Panes 写入的 trust 值带行内注释标记，供 `cleanup_user_injections`
    /// 识别归属——这是唯一持久改变用户 codex 安全边界的写入，必须可回收。
    /// inline table 内不允许注释（TOML 语法），inline 形态下不打标记，
    /// 清理时保守跳过。
    fn trusted_value(inline: bool) -> Item {
        let mut value = toml_edit::Value::from("trusted");
        if !inline {
            value
                .decor_mut()
                .set_suffix(format!(" # {CCPANES_TRUST_MARKER}"));
        }
        Item::Value(value)
    }

    fn new_trusted_project_item(inline: bool) -> Item {
        if inline {
            let mut table = toml_edit::InlineTable::new();
            table.insert("trust_level", toml_edit::Value::from("trusted"));
            Item::Value(toml_edit::Value::InlineTable(table))
        } else {
            let mut table = toml_edit::Table::new();
            table.insert("trust_level", Self::trusted_value(false));
            Item::Table(table)
        }
    }

    /// trust_level 值是否带 CC-Panes 归属标记（行内注释）。
    fn is_ccpanes_marked_item(item: &Item) -> bool {
        item.as_value()
            .map(|value| value.decor().suffix())
            .and_then(|suffix| suffix.and_then(|raw| raw.as_str()))
            .map(|suffix| suffix.contains(CCPANES_TRUST_MARKER))
            .unwrap_or(false)
    }

    /// 卸载清理：移除带标记的 trust 条目 + 签名匹配的 ccpanes MCP 段。
    /// 只认自己的标记/签名，用户手写的 trust 与同名段一律不碰。
    fn remove_ccpanes_injections_at(path: &Path) -> Result<bool> {
        if !path.is_file() {
            return Ok(false);
        }
        let content = fs::read_to_string(path)
            .with_context(|| format!("failed to read Codex config {}", path.display()))?;
        let mut document = content
            .parse::<DocumentMut>()
            .with_context(|| format!("failed to parse Codex config {}", path.display()))?;

        let mut changed = false;
        if let Some(projects) = document
            .get_mut("projects")
            .and_then(Item::as_table_like_mut)
        {
            let keys = projects
                .iter()
                .map(|(key, _)| key.to_string())
                .collect::<Vec<_>>();
            for key in keys {
                let Some(project) = projects.get_mut(&key).and_then(Item::as_table_like_mut) else {
                    continue;
                };
                let marked = project
                    .get("trust_level")
                    .map(Self::is_ccpanes_marked_item)
                    .unwrap_or(false);
                if !marked {
                    continue;
                }
                project.remove("trust_level");
                changed = true;
                if project.is_empty() {
                    projects.remove(&key);
                }
            }
        }

        let stale_mcp = document
            .get("mcp_servers")
            .and_then(|servers| servers.get("ccpanes"))
            .map(Self::is_stale_global_ccpanes_mcp_config)
            .unwrap_or(false);
        if stale_mcp {
            if let Some(servers) = document
                .get_mut("mcp_servers")
                .and_then(Item::as_table_like_mut)
            {
                servers.remove("ccpanes");
                changed = true;
            }
        }

        if !changed {
            return Ok(false);
        }
        Self::write_file_via_temp_rename(path, &document.to_string())?;
        Ok(true)
    }

    fn host_project_trust_key(project_path: &str) -> String {
        if cfg!(windows) {
            project_path.to_ascii_lowercase()
        } else {
            project_path.to_string()
        }
    }

    #[cfg(any(windows, test))]
    fn posix_parent(path: &str) -> Option<&str> {
        let path = path.trim_end_matches('/');
        let index = path.rfind('/')?;
        Some(if index == 0 { "/" } else { &path[..index] })
    }

    #[cfg(any(windows, test))]
    fn posix_file_name(path: &str) -> Option<&str> {
        path.trim_end_matches('/').rsplit('/').next()
    }

    #[cfg(any(windows, test))]
    fn wsl_main_repo_trust_key(project_path: &str, dot_git_content: &str) -> Option<String> {
        let git_dir = dot_git_content.trim().strip_prefix("gitdir:")?.trim();
        if git_dir.is_empty() {
            return None;
        }

        // Windows 侧 git 写的 gitdir 是盘符路径（`D:/repo/.git/worktrees/x`）。旧实现把它当
        // 相对路径拼到 cwd 后面，产出 `/mnt/d/wt/D:/repo` 这种脏 key；先转成 WSL 视角。
        let resolved = if git_dir.starts_with('/') {
            git_dir.to_string()
        } else if let Some(posix) =
            cc_panes_paths::to_wsl_posix(git_dir, cc_panes_paths::DEFAULT_WSL_MOUNT_ROOT)
        {
            posix
        } else {
            format!("{}/{git_dir}", project_path.trim_end_matches('/'))
        };
        let worktrees_dir = Self::posix_parent(&resolved)?;
        if Self::posix_file_name(worktrees_dir) != Some("worktrees") {
            return None;
        }
        let common_dir = Self::posix_parent(worktrees_dir)?;
        if Self::posix_file_name(common_dir) != Some(".git") {
            return None;
        }
        Self::posix_parent(common_dir).map(str::to_string)
    }

    #[cfg(any(windows, test))]
    fn wsl_project_trust_keys(project_path: &str, dot_git_content: Option<&str>) -> Vec<String> {
        let project_path = if project_path.len() > 1 {
            project_path.trim_end_matches('/')
        } else {
            project_path
        };
        if project_path.is_empty() {
            return Vec::new();
        }

        let mut keys = vec![project_path.to_string()];
        if let Some(main_repo) = dot_git_content
            .and_then(|content| Self::wsl_main_repo_trust_key(project_path, content))
            .filter(|key| key != project_path)
        {
            keys.push(main_repo);
        }
        keys.retain(|key| {
            let dirty = Self::is_dirty_wsl_trust_key(key);
            if dirty {
                warn!(
                    trust_key = %key,
                    "codex(wsl): refusing to write malformed project trust key"
                );
            }
            !dirty
        });
        keys
    }

    /// WSL trust key 的脏形态护栏：路径里夹着盘符（`/x/D:/y`），或挂载盘套挂载盘
    /// （`/mnt/c/mnt/d`）。这些都是把 Windows 路径当相对路径拼接的产物，codex 永远不会
    /// 以它们为 cwd，写进去只会污染用户的 config.toml。
    #[cfg(any(windows, test))]
    fn is_dirty_wsl_trust_key(key: &str) -> bool {
        let bytes = key.as_bytes();
        let embedded_drive = bytes.windows(4).any(|window| {
            window[0] == b'/'
                && window[1].is_ascii_alphabetic()
                && window[2] == b':'
                && window[3] == b'/'
        }) || (bytes.len() >= 3
            && bytes[bytes.len() - 3] == b'/'
            && bytes[bytes.len() - 2].is_ascii_alphabetic()
            && bytes[bytes.len() - 1] == b':');
        let nested_mount = cc_panes_paths::mnt_drive_letter(key).is_some()
            && key
                .get("/mnt/x".len()..)
                .is_some_and(|rest| cc_panes_paths::mnt_drive_letter(rest).is_some());
        embedded_drive || nested_mount
    }

    /// 一次性清扫旧版本写进 WSL config.toml 的脏 trust key。
    ///
    /// 只删带 [`CCPANES_TRUST_MARKER`] 的条目（确属 CC-Panes 写入）；没有标记的只 warn，
    /// 由用户自己决定。删除前把原文件备份到同目录 `config.toml.bak-<unix 秒>`。
    /// 返回删除的条目数；没有可删的条目时不写文件。
    #[cfg(any(windows, test))]
    fn cleanup_dirty_wsl_trust_keys_at(path: &Path) -> Result<usize> {
        if !path.is_file() {
            return Ok(0);
        }
        let content = fs::read_to_string(path)
            .with_context(|| format!("failed to read Codex config {}", path.display()))?;
        let mut document = content
            .parse::<DocumentMut>()
            .with_context(|| format!("failed to parse Codex config {}", path.display()))?;
        let Some(projects) = document
            .get_mut("projects")
            .and_then(Item::as_table_like_mut)
        else {
            return Ok(0);
        };

        let dirty_keys = projects
            .iter()
            .map(|(key, _)| key.to_string())
            .filter(|key| Self::is_dirty_wsl_trust_key(key))
            .collect::<Vec<_>>();
        let mut removed = 0;
        for key in dirty_keys {
            let marked = projects
                .get(&key)
                .and_then(Item::as_table_like)
                .and_then(|project| project.get("trust_level"))
                .is_some_and(Self::is_ccpanes_marked_item);
            if !marked {
                warn!(
                    config = %path.display(),
                    trust_key = %key,
                    "codex(wsl): malformed project trust key is not managed by cc-panes; leaving it"
                );
                continue;
            }
            let Some(project) = projects.get_mut(&key).and_then(Item::as_table_like_mut) else {
                continue;
            };
            project.remove("trust_level");
            if project.is_empty() {
                projects.remove(&key);
            }
            removed += 1;
        }
        if removed == 0 {
            return Ok(0);
        }

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or_default();
        let backup_path = Self::sibling_path_with_suffix(path, &format!(".bak-{stamp}"));
        fs::copy(path, &backup_path).with_context(|| {
            format!(
                "failed to write Codex config backup {}",
                backup_path.display()
            )
        })?;
        Self::write_file_via_temp_rename(path, &document.to_string())?;
        Ok(removed)
    }

    fn ensure_yolo_local_project_trust(ctx: &CliAdapterContext) {
        if !ctx.yolo_mode {
            return;
        }
        let Some(home) = Self::codex_home(ctx) else {
            tracing::warn!("codex: unable to resolve CODEX_HOME for project trust prewrite");
            return;
        };
        let project_path = ctx
            .workspace_path
            .as_deref()
            .unwrap_or(ctx.project_path.as_str());
        let trust_keys = vec![Self::host_project_trust_key(project_path)];
        // 登录账号目录里的 config.toml 是指向默认目录的链接：写原件，否则「临时文件 +
        // rename」会把链接换成一份私有副本，设置从此不再共享。
        let config_path = crate::resolve_link_target(&home.join("config.toml"));
        match Self::prewrite_trusted_projects_at(
            &config_path,
            &trust_keys,
            true,
            Some(&ctx.data_dir),
        ) {
            Ok(true) => info!(
                config = %config_path.display(),
                project_path,
                "codex: trusted YOLO launch directory"
            ),
            Ok(false) => {}
            Err(error) => tracing::warn!(
                config = %config_path.display(),
                project_path,
                error = %error,
                "codex: failed to prewrite YOLO project trust; continuing launch"
            ),
        }
    }

    #[cfg(windows)]
    fn resolve_wsl_trust_paths(
        wsl_path: &Path,
        distro: &str,
        project_path: &str,
    ) -> Option<(PathBuf, String, PathBuf)> {
        let script = r#"cfg="${CODEX_HOME:-$HOME/.codex}/config.toml"
mkdir -p "$(dirname "$cfg")" || exit 1
target="$CCPANES_TRUST_TARGET"
case "$target" in
  "~"|"~/") target="$HOME" ;;
  "~/"*) target="$HOME/${target:2}" ;;
esac
cd -- "$target" || exit 1
cwd="$(pwd -P)" || exit 1
printf '%s\n%s\n%s\n' "$(wslpath -w "$cfg")" "$cwd" "$(wslpath -w "$cwd/.git")""#;
        let output = crate::run_wsl_script_via_stdin(
            wsl_path,
            distro,
            script,
            &[("CCPANES_TRUST_TARGET", project_path)],
        )?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut lines = stdout.lines().map(|line| line.trim_end_matches('\r'));
        let config_path = PathBuf::from(lines.next()?);
        let project_path = lines.next()?.to_string();
        let dot_git_path = PathBuf::from(lines.next()?);
        // argv 时代的坏数据形态是「exit 0 + 空行」——空值必须视为失败
        if config_path.as_os_str().is_empty() || project_path.is_empty() {
            return None;
        }
        Some((config_path, project_path, dot_git_path))
    }

    #[cfg(windows)]
    fn ensure_yolo_wsl_project_trust(
        wsl_path: &Path,
        distro: &str,
        project_path: &str,
        yolo_mode: bool,
    ) {
        if !yolo_mode {
            return;
        }
        let Some((config_path, project_path, dot_git_path)) =
            Self::resolve_wsl_trust_paths(wsl_path, distro, project_path)
        else {
            tracing::warn!(
                distro,
                project_path,
                "codex(wsl): failed to resolve project trust paths; continuing launch"
            );
            return;
        };
        match Self::cleanup_dirty_wsl_trust_keys_at(&config_path) {
            Ok(0) => {}
            Ok(removed) => info!(
                config = %config_path.display(),
                distro,
                removed,
                "codex(wsl): removed malformed cc-panes project trust keys"
            ),
            Err(error) => tracing::warn!(
                config = %config_path.display(),
                distro,
                error = %error,
                "codex(wsl): failed to clean malformed project trust keys; continuing launch"
            ),
        }
        let dot_git_content = fs::read_to_string(dot_git_path).ok();
        let trust_keys = Self::wsl_project_trust_keys(&project_path, dot_git_content.as_deref());
        match Self::prewrite_trusted_projects_at(&config_path, &trust_keys, true, None) {
            Ok(true) => info!(
                config = %config_path.display(),
                distro,
                project_path,
                trust_keys = ?trust_keys,
                "codex(wsl): trusted YOLO launch directory"
            ),
            Ok(false) => {}
            Err(error) => tracing::warn!(
                config = %config_path.display(),
                distro,
                project_path,
                error = %error,
                "codex(wsl): failed to prewrite YOLO project trust; continuing launch"
            ),
        }
    }

    #[cfg(not(windows))]
    fn ensure_yolo_wsl_project_trust(
        _wsl_path: &Path,
        _distro: &str,
        _project_path: &str,
        _yolo_mode: bool,
    ) {
    }

    // 同 atomic_file::replace_file：cfg(test) 下的 return 是结构性的，去掉会让
    // cfg(not(test)) 那段在测试构建里被执行。
    #[allow(clippy::needless_return)]
    fn migrate_stale_global_ccpanes_mcp_config(data_dir: &Path) {
        #[cfg(test)]
        {
            let _ = data_dir;
            return;
        }

        #[cfg(not(test))]
        {
            let Some(home) = Self::real_codex_home() else {
                return;
            };
            let path = home.join("config.toml");
            match Self::migrate_stale_global_ccpanes_mcp_config_at(&path, Some(data_dir)) {
                Ok(true) => info!(
                    config = %path.display(),
                    "codex: removed stale global ccpanes MCP config"
                ),
                Ok(false) => {}
                Err(error) => tracing::warn!(
                    config = %path.display(),
                    error = %error,
                    "codex: failed to migrate stale global ccpanes MCP config"
                ),
            }
        }
    }

    fn migrate_stale_global_ccpanes_mcp_config_at(
        path: &Path,
        data_dir: Option<&Path>,
    ) -> Result<bool> {
        if !path.exists() {
            return Ok(false);
        }

        let content = fs::read_to_string(path)
            .with_context(|| format!("failed to read Codex config {}", path.display()))?;
        let mut document = content
            .parse::<DocumentMut>()
            .with_context(|| format!("failed to parse Codex config {}", path.display()))?;

        let should_remove = document
            .get("mcp_servers")
            .and_then(|servers| servers.get("ccpanes"))
            .map(Self::is_stale_global_ccpanes_mcp_config)
            .unwrap_or(false);

        if !should_remove {
            return Ok(false);
        }

        let backup_path = Self::sibling_path_with_suffix(path, ".bak");
        crate::config_backup::back_up_once(path, &backup_path, data_dir)?;

        if let Some(servers) = document
            .get_mut("mcp_servers")
            .and_then(Item::as_table_like_mut)
        {
            servers.remove("ccpanes");
        }

        Self::write_file_via_temp_rename(path, &document.to_string())?;
        Ok(true)
    }

    /// WSL 版 stale ccpanes 迁移：清掉 **WSL 内** `~/.codex/config.toml`（或 `$CODEX_HOME`）里
    /// 残留的旧 CC-Panes ccpanes 段——WSL codex 读的是 Linux 侧这份配置，本地迁移够不到它。
    /// 复用与本地完全相同的签名匹配 + 备份 + 原子写，只是文件经 `wsl.exe wslpath -w` 定位为
    /// Windows UNC 路径。best-effort，失败不阻断启动。
    #[cfg(windows)]
    pub fn migrate_stale_wsl_ccpanes_mcp_config(wsl_path: &Path, distro: &str) {
        // 每进程每 distro 只跑一次：这是一次性迁移，每次 create_session 都冷跑一次
        // wsl.exe（wslpath）+ UNC IO 会把 daemon 客户端的 read 超时吃穿。
        // 成功失败都记为已跑——best-effort，daemon/app 重启自然重试。
        if Self::wsl_migration_already_attempted(distro) {
            return;
        }
        let Some(win_path) = Self::resolve_wsl_codex_config_windows_path(wsl_path, distro) else {
            return;
        };
        match Self::migrate_stale_global_ccpanes_mcp_config_at(&win_path, None) {
            Ok(true) => info!(
                config = %win_path.display(),
                distro,
                "codex(wsl): removed stale global ccpanes MCP config"
            ),
            Ok(false) => {}
            Err(error) => tracing::warn!(
                config = %win_path.display(),
                distro,
                error = %error,
                "codex(wsl): failed to migrate stale global ccpanes MCP config"
            ),
        }
    }

    #[cfg(not(windows))]
    pub fn migrate_stale_wsl_ccpanes_mcp_config(_wsl_path: &Path, _distro: &str) {}

    /// check-and-insert：返回该 distro 是否已尝试过迁移（首次调用返回 false 并登记）。
    #[cfg(windows)]
    fn wsl_migration_already_attempted(distro: &str) -> bool {
        use std::collections::HashSet;
        use std::sync::{Mutex, OnceLock};
        static ATTEMPTED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
        let attempted = ATTEMPTED.get_or_init(|| Mutex::new(HashSet::new()));
        match attempted.lock() {
            Ok(mut set) => !set.insert(distro.to_string()),
            // 锁中毒时宁可重跑迁移也不跳过
            Err(_) => false,
        }
    }

    /// 在 WSL 内解析 codex config 路径（`$CODEX_HOME/config.toml`，否则 `$HOME/.codex/config.toml`），
    /// 存在则 `wslpath -w` 转成 Windows 可访问路径（UNC）。文件不存在 / 解析失败 → None。
    #[cfg(windows)]
    fn resolve_wsl_codex_config_windows_path(wsl_path: &Path, distro: &str) -> Option<PathBuf> {
        let script = r#"cfg="${CODEX_HOME:-$HOME/.codex}/config.toml"; [ -f "$cfg" ] || exit 0; wslpath -w "$cfg""#;
        let output = crate::run_wsl_script_via_stdin(wsl_path, distro, script, &[])?;
        let win = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if win.is_empty() {
            None
        } else {
            Some(PathBuf::from(win))
        }
    }

    fn is_stale_global_ccpanes_mcp_config(server: &Item) -> bool {
        let old_url_signature = server
            .get("url")
            .and_then(Item::as_str)
            .map(Self::is_old_ccpanes_mcp_url)
            .unwrap_or(false);
        let old_bearer_env =
            server.get("bearer_token_env_var").and_then(Item::as_str) == Some("CC_PANES_API_TOKEN");
        old_url_signature || old_bearer_env
    }

    fn is_old_ccpanes_mcp_url(url: &str) -> bool {
        let Some(after_scheme) = url
            .strip_prefix("http://")
            .or_else(|| url.strip_prefix("https://"))
        else {
            return false;
        };

        let authority_end = after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len());
        let authority = after_scheme[..authority_end]
            .rsplit('@')
            .next()
            .unwrap_or_default();
        let host = if let Some(rest) = authority.strip_prefix('[') {
            rest.split(']').next().unwrap_or_default()
        } else {
            authority.split(':').next().unwrap_or_default()
        };
        let host = host.to_ascii_lowercase();
        let is_loopback = host == "localhost" || host == "127.0.0.1" || host == "::1";
        if !is_loopback {
            return false;
        }

        let path_and_after = &after_scheme[authority_end..];
        let path = path_and_after.split(['?', '#']).next().unwrap_or_default();
        if !path.starts_with("/mcp") {
            return false;
        }

        let query = path_and_after
            .split_once('?')
            .map(|(_, query)| query.split('#').next().unwrap_or_default())
            .unwrap_or_default();
        query
            .split('&')
            .filter(|part| !part.is_empty())
            .any(|part| part.split('=').next() == Some("token"))
    }

    fn sibling_path_with_suffix(path: &Path, suffix: &str) -> PathBuf {
        let mut file_name = path
            .file_name()
            .unwrap_or_else(|| OsStr::new("config.toml"))
            .to_os_string();
        file_name.push(suffix);
        path.with_file_name(file_name)
    }

    fn write_file_via_temp_rename(path: &Path, content: &str) -> Result<()> {
        // 复用共享的加固原子写（temp + fsync + 带重试的 rename），避免各处重复实现，
        // 也修掉旧版 remove-then-rename 在第二步失败时目标文件消失的窗口。
        crate::fs_atomic::write_atomic(path, content)
    }

    /// 旧隔离目录根：历史上 CC-Panes 把 Codex 关进 `~/.cache/cc-panes/codex-home/{sessionId}`，
    /// 现已去隔离（直用真实 ~/.codex），此根仅用于一次性迁移旧会话历史。
    fn legacy_isolated_home_root() -> Option<PathBuf> {
        dirs::home_dir().map(|home| home.join(".cache").join("cc-panes").join("codex-home"))
    }

    /// 一次性把旧隔离目录里的会话历史救回真实 ~/.codex/sessions，让旧对话能 resume。
    ///
    /// 旧隔离目录结构为 `<root>/<sessionId>/sessions/YYYY/MM/DD/rollout-*.jsonl`。
    /// 按原相对路径补齐到真实 home 的 sessions 下（目标已存在则跳过，绝不覆盖）。
    /// best-effort：任何步骤失败都不阻断启动；用 marker 文件避免每次启动重扫。
    fn migrate_legacy_isolated_sessions() {
        let Some(root) = Self::legacy_isolated_home_root() else {
            return;
        };
        let marker = root.parent().map(|p| p.join(".codex-home-migrated"));
        if let Some(ref m) = marker {
            if m.exists() {
                return;
            }
        }
        let Some(real_home) = Self::real_codex_home() else {
            return;
        };
        let real_sessions = real_home.join("sessions");

        let Ok(entries) = fs::read_dir(&root) else {
            // 根不存在（从未隔离过）也算"已迁移"，写 marker 避免反复 read_dir。
            if let Some(ref m) = marker {
                let _ = fs::write(m, "");
            }
            return;
        };

        for entry in entries.flatten() {
            let src_sessions = entry.path().join("sessions");
            if !src_sessions.is_dir() {
                continue;
            }
            Self::copy_sessions_tree(&src_sessions, &real_sessions);
        }

        if let Some(ref m) = marker {
            let _ = fs::write(m, "");
        }
    }

    /// 递归拷贝 sessions 子树，目标已存在的文件跳过（不覆盖真实历史）。best-effort。
    fn copy_sessions_tree(src: &Path, dst: &Path) {
        let Ok(entries) = fs::read_dir(src) else {
            return;
        };
        if fs::create_dir_all(dst).is_err() {
            return;
        }
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let child_src = entry.path();
            let child_dst = dst.join(entry.file_name());
            if file_type.is_dir() {
                Self::copy_sessions_tree(&child_src, &child_dst);
            } else if file_type.is_file() && !child_dst.exists() {
                let _ = fs::copy(&child_src, &child_dst);
            }
        }
    }

    fn push_mcp_isolation_overrides_for_names(
        args: &mut Vec<String>,
        allowed_server_ids: &[String],
        configured_server_names: BTreeSet<String>,
    ) {
        let allowed = allowed_server_ids
            .iter()
            .map(String::as_str)
            .collect::<HashSet<_>>();
        let mut server_names = configured_server_names;
        server_names.extend(allowed_server_ids.iter().cloned());
        server_names.insert("ccpanes".to_string());

        for name in server_names {
            if !allowed.contains(name.as_str()) {
                Self::push_mcp_enabled_override(args, &name, false);
            }
        }
    }

    fn push_mcp_isolation_overrides(args: &mut Vec<String>, ctx: &CliAdapterContext) {
        if !ctx.disable_unlisted_mcp_servers {
            return;
        }
        Self::push_mcp_isolation_overrides_for_names(
            args,
            &ctx.allowed_mcp_server_ids,
            Self::configured_mcp_server_names(ctx),
        );
    }

    fn project_codex_dir(project_path: &Path) -> PathBuf {
        project_path.join(".codex")
    }

    fn config_path(project_path: &Path) -> PathBuf {
        Self::project_codex_dir(project_path).join("config.toml")
    }

    fn hooks_path(project_path: &Path) -> PathBuf {
        Self::project_codex_dir(project_path).join("hooks.json")
    }

    fn project_path_conflict_reason(project_path: &Path) -> Option<String> {
        let codex_path = project_path.join(".codex");
        if codex_path.is_file() {
            return Some(DOT_CODEX_FILE_CONFLICT.to_string());
        }

        None
    }

    fn project_unsupported_reason(project_path: &Path) -> Option<String> {
        if cfg!(windows) {
            return Some(TOOL_UNSUPPORTED_ON_WINDOWS.to_string());
        }

        Self::project_path_conflict_reason(project_path)
    }

    fn build_hook_command(binary_path: &Path, def: &HookDef, shell: HookCommandShell) -> String {
        build_guarded_hook_command(binary_path, def.subcommand, shell)
    }

    fn unsupported_statuses(reason: &str) -> Vec<ProjectHookStatus> {
        HOOK_DEFS
            .iter()
            .map(|def| ProjectHookStatus {
                name: def.name.to_string(),
                label: def.label.to_string(),
                enabled: false,
                supported: false,
                reason: Some(reason.to_string()),
            })
            .collect()
    }

    fn read_hooks_json(project_path: &Path) -> Result<serde_json::Value> {
        let path = Self::hooks_path(project_path);
        if !path.exists() {
            return Ok(serde_json::json!({}));
        }
        let content = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&content)?)
    }

    fn write_hooks_json(project_path: &Path, value: &serde_json::Value) -> Result<()> {
        let codex_dir = Self::project_codex_dir(project_path);
        fs::create_dir_all(&codex_dir)?;
        // 原子写：并发/中断下不留半截 JSON（对齐用户全局路径的纪律）
        crate::fs_atomic::write_atomic(
            &Self::hooks_path(project_path),
            serde_json::to_string_pretty(value)?,
        )?;
        Ok(())
    }

    fn hook_enabled_in_json(hooks_json: &serde_json::Value, def: &HookDef) -> bool {
        hooks_json
            .get("hooks")
            .and_then(|hooks| hooks.get(def.event))
            .and_then(|entries| entries.as_array())
            .map(|entries| {
                entries.iter().any(|entry| {
                    entry
                        .get("hooks")
                        .and_then(|hooks| hooks.as_array())
                        .map(|items| {
                            items.iter().any(|hook| {
                                hook.get("command")
                                    .and_then(|cmd| cmd.as_str())
                                    .map(|cmd| {
                                        (cmd.contains(HOOK_BINARY_NAME)
                                            || cmd.contains(LEGACY_HOOK_BINARY_NAME))
                                            && cmd.contains(def.subcommand)
                                    })
                                    .unwrap_or(false)
                            })
                        })
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    }

    fn is_ccpanes_hook_entry(entry: &serde_json::Value) -> bool {
        entry
            .get("hooks")
            .and_then(|hooks| hooks.as_array())
            .map(|items| {
                items.iter().any(|hook| {
                    hook.get("command")
                        .and_then(|cmd| cmd.as_str())
                        .map(|cmd| {
                            cmd.contains(HOOK_BINARY_NAME) || cmd.contains(LEGACY_HOOK_BINARY_NAME)
                        })
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    }

    fn merge_hook_entry(
        hooks_obj: &mut serde_json::Map<String, serde_json::Value>,
        event: &str,
        entry: serde_json::Value,
    ) {
        if let Some(entries) = hooks_obj
            .entry(event.to_string())
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
        {
            entries.retain(|existing| !Self::is_ccpanes_hook_entry(existing));
            entries.push(entry);
        }
    }

    fn remove_hook_entries(
        hooks_obj: &mut serde_json::Map<String, serde_json::Value>,
        event: &str,
    ) {
        if let Some(entries) = hooks_obj
            .get_mut(event)
            .and_then(|value| value.as_array_mut())
        {
            entries.retain(|entry| !Self::is_ccpanes_hook_entry(entry));
        }
    }

    fn read_config_toml(project_path: &Path) -> Result<toml::Value> {
        let path = Self::config_path(project_path);
        if !path.exists() {
            return Ok(toml::Value::Table(Default::default()));
        }
        let content = fs::read_to_string(path)?;
        Ok(toml::from_str(&content)?)
    }

    fn write_config_toml(project_path: &Path, value: &toml::Value) -> Result<()> {
        let codex_dir = Self::project_codex_dir(project_path);
        fs::create_dir_all(&codex_dir)?;
        // 原子写：并发/中断下不留半截 TOML（对齐用户全局路径的纪律）
        crate::fs_atomic::write_atomic(
            &Self::config_path(project_path),
            toml::to_string_pretty(value)?,
        )?;
        Ok(())
    }

    fn ensure_hooks_feature(project_path: &Path) -> Result<()> {
        let mut config = Self::read_config_toml(project_path)?;
        let table = config
            .as_table_mut()
            .ok_or_else(|| anyhow!("Codex config root must be a TOML table"))?;
        let features = table
            .entry("features")
            .or_insert_with(|| toml::Value::Table(Default::default()));
        let features_table = features
            .as_table_mut()
            .ok_or_else(|| anyhow!("Codex config [features] must be a TOML table"))?;
        Self::apply_hooks_feature_keys(features_table, Self::codex_uses_hooks_key_only());
        Self::write_config_toml(project_path, &config)
    }

    /// 按 `hooks_only` 写 `[features]` 下的 hooks 相关键（纯函数，便于确定性单测）：
    /// - `hooks_only=true`（Codex >= 0.135）：只写新 `hooks`，并清除已废弃的 `codex_hooks`，
    ///   避免 0.136 的 deprecated 警告。
    /// - `hooks_only=false`（旧版 / 版本探测失败）：双写 `hooks` + `codex_hooks`，确保旧版
    ///   Codex 仍能识别 hook（保守、不丢功能）。
    fn apply_hooks_feature_keys(features_table: &mut toml::value::Table, hooks_only: bool) {
        features_table.insert("hooks".to_string(), toml::Value::Boolean(true));
        if hooks_only {
            features_table.remove("codex_hooks");
        } else {
            features_table.insert("codex_hooks".to_string(), toml::Value::Boolean(true));
        }
    }

    /// 是否采用「仅新 hooks 键」写法：探测 host `codex --version` 是否 >= 0.135，
    /// 进程内缓存只跑一次。探测失败 / 无法解析版本 → false（保守双写）。
    /// 注：WSL 启动写的 config 由 WSL 内 codex 读取，此处以 host codex 版本近似（host 与
    /// WSL 的 codex 通常同源）；探测失败回退双写对两侧都安全，不会让旧版丢 hook。
    fn codex_uses_hooks_key_only() -> bool {
        use std::sync::OnceLock;
        static CACHE: OnceLock<bool> = OnceLock::new();
        *CACHE.get_or_init(|| {
            Self::detect_host_codex_version()
                .map(|(major, minor)| (major, minor) >= (0, 135))
                .unwrap_or(false)
        })
    }

    /// 跑 host `codex --version` 并解析 `(major, minor)`；失败返回 None。
    fn detect_host_codex_version() -> Option<(u32, u32)> {
        let path = resolve_executable("codex").ok()?;
        let mut cmd = std::process::Command::new(path);
        cmd.arg("--version");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let output = cmd.output().ok()?;
        if !output.status.success() {
            return None;
        }
        Self::parse_codex_version(&String::from_utf8_lossy(&output.stdout))
    }

    /// 从 `codex-cli 0.136.0` 之类文本中解析首个 `X.Y` 版本号。
    fn parse_codex_version(text: &str) -> Option<(u32, u32)> {
        for token in text.split_whitespace() {
            let cleaned = token.trim_matches(|c: char| !c.is_ascii_digit() && c != '.');
            let mut parts = cleaned.split('.');
            if let (Some(major), Some(minor)) = (parts.next(), parts.next()) {
                if let (Ok(major), Ok(minor)) = (major.parse::<u32>(), minor.parse::<u32>()) {
                    return Some((major, minor));
                }
            }
        }
        None
    }

    fn sync_project_hooks_inner(
        &self,
        project_path: &Path,
        hook_binary_path: Option<&Path>,
        desired: &HashMap<String, bool>,
        allow_windows_host: bool,
    ) -> Result<()> {
        let unsupported = if allow_windows_host {
            Self::project_path_conflict_reason(project_path)
        } else {
            Self::project_unsupported_reason(project_path)
        };
        if let Some(reason) = unsupported {
            return Err(anyhow!(reason));
        }

        let session_enabled = desired.get("session-inject").copied().unwrap_or(true);
        if session_enabled && hook_binary_path.is_none() {
            return Err(anyhow!("cc-panes-cli-hook binary not found"));
        }

        Self::ensure_hooks_feature(project_path)?;

        let mut hooks_json = Self::read_hooks_json(project_path)?;
        let hooks_root = hooks_json
            .as_object_mut()
            .ok_or_else(|| anyhow!("Codex hooks.json root must be a JSON object"))?
            .entry("hooks")
            .or_insert_with(|| serde_json::json!({}));
        let hooks_obj = hooks_root
            .as_object_mut()
            .ok_or_else(|| anyhow!("Codex hooks field must be a JSON object"))?;

        for def in HOOK_DEFS {
            if !def.supported {
                Self::remove_hook_entries(hooks_obj, def.event);
                continue;
            }

            if desired
                .get(def.name)
                .copied()
                .unwrap_or(def.default_enabled)
            {
                let shell = if allow_windows_host || !cfg!(windows) {
                    HookCommandShell::Posix
                } else {
                    HookCommandShell::Windows
                };
                let command = Self::build_hook_command(
                    hook_binary_path.expect("checked above when session hook enabled"),
                    def,
                    shell,
                );
                let mut entry = serde_json::json!({
                    "hooks": [{
                        "type": "command",
                        "command": command,
                        "timeout": def.timeout,
                        "statusMessage": "CC-Panes hook"
                    }]
                });
                if !def.matcher.is_empty() {
                    entry["matcher"] = def.matcher.into();
                }
                Self::merge_hook_entry(hooks_obj, def.event, entry);
            } else {
                Self::remove_hook_entries(hooks_obj, def.event);
            }
        }

        hooks_obj.retain(|_, value| {
            value
                .as_array()
                .map(|items| !items.is_empty())
                .unwrap_or(true)
        });
        Self::write_hooks_json(project_path, &hooks_json)
    }

    /// Sync hooks for a Codex process that will run inside WSL while the
    /// CC-Panes host is Windows. The project path is still written by the host,
    /// but the hook command itself must be executable from WSL.
    pub fn sync_project_hooks_for_wsl_launch(
        &self,
        project_path: &Path,
        hook_binary_path: &Path,
        desired: &HashMap<String, bool>,
    ) -> Result<()> {
        self.sync_project_hooks_inner(project_path, Some(hook_binary_path), desired, true)
    }
}

impl Default for CodexAdapter {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_codex_user_mcp(content: &str) -> Result<Vec<crate::discovery::UserMcpServer>, String> {
    use crate::discovery::{parse_user_mcp, UserMcpDialect, UserMcpFormat};
    parse_user_mcp(
        content,
        &UserMcpDialect {
            format: UserMcpFormat::Toml,
            servers_keys: &["mcp_servers"],
            url_keys: &[("url", "http")],
            header_keys: &["http_headers"],
        },
    )
}

impl CliToolAdapter for CodexAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn cleanup_user_injections(&self) -> Result<Vec<PathBuf>> {
        let Some(home) = Self::real_codex_home() else {
            return Ok(Vec::new());
        };
        let path = home.join("config.toml");
        if Self::remove_ccpanes_injections_at(&path)? {
            Ok(vec![path])
        } else {
            Ok(Vec::new())
        }
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        &self.caps
    }

    /// `$CODEX_HOME/skills`（默认 `~/.codex/skills`；0.177.4 `codex debug prompt-input` 实测）。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        Self::real_codex_home().map(|home| home.join("skills"))
    }

    /// 只读 `.agents/skills`，不读 `.codex/skills`（0.169.0 实测，docs/110 批 5）。
    fn project_skill_roots(&self) -> &'static [&'static str] {
        &[".agents/skills"]
    }

    /// `$CODEX_HOME/config.toml` 的 `[mcp_servers.<name>]`，请求头键是 `http_headers`。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        crate::discovery::UserMcpConfig::at(
            Self::real_codex_home().map(|home| home.join("config.toml")),
            parse_codex_user_mcp,
        )
    }

    /// thread-id 写进终端标题（`tui.terminal_title`）；升版曾让标题链路失灵（docs/45），
    /// 所以扫 rollout 兜底。
    fn resume_id_strategy(&self) -> crate::ResumeIdStrategy {
        crate::ResumeIdStrategy::TerminalTitle {
            fallback: crate::SessionScan {
                store: crate::SessionStore::CodexRollouts,
                runtimes: crate::ResumeIdRuntimes::LOCAL_AND_WSL,
            },
        }
    }

    /// 只有 YOLO 启动才信任启动目录；不理会「已登记目录」。
    fn prepare_trust(&self, request: &crate::TrustRequest<'_>) {
        match request {
            crate::TrustRequest::Wsl {
                wsl_path,
                distro,
                project_cwd,
                yolo_mode,
            } => Self::ensure_yolo_wsl_project_trust(wsl_path, distro, project_cwd, *yolo_mode),
            crate::TrustRequest::RegisteredLocal { .. } => {}
        }
    }

    /// WSL 侧的 trust 与技能写在发行版内的 `$CODEX_HOME`，注入面与清理面必须对称。
    fn uninstall_residues(&self) -> Vec<crate::UninstallResidue> {
        use crate::{ResidueBase, ResidueKind, UninstallResidue};
        const WSL_HOME: ResidueBase = ResidueBase::WslCliHome {
            env: "CODEX_HOME",
            default_dir: ".codex",
        };
        vec![
            UninstallResidue::host_recorded_backup(".codex/config.toml.bak"),
            UninstallResidue::wsl(WSL_HOME, "config.toml", ResidueKind::ManagedConfig),
            UninstallResidue::wsl(WSL_HOME, "skills", ResidueKind::SkillsRoot),
        ]
    }

    /// 与宿主 `cleanup_user_injections` 同口径，`path` 可以是 `\\wsl.localhost\...` UNC。
    fn cleanup_user_config_at(&self, path: &Path) -> Result<bool> {
        Self::remove_ccpanes_injections_at(path)
    }

    /// docs/110 批 0：当前代码的真实注入面（不是目标形态），守卫见 tests/injection_profile_honesty.rs。
    /// - MCP：每次启动 `-c mcp_servers.*`；隔离用 `enabled=false` 显式禁用；不支持 SSE。
    /// - 技能：逐个链接进启动目录的 `.agents/skills/<name>`（收据 + exclude + 租约，§7 #1）。
    ///   WSL 下技能链接进 guest 的 `~/.codex/skills`（Full），MCP 只进 HTTP 型（Partial）。
    fn injection_profile(&self) -> crate::InjectionProfile {
        use crate::injection_profile::*;
        InjectionProfile {
            mcp: McpInjection {
                ccpanes: McpChannel::SessionFlag,
                ctl_proxy: true,
                shared: true,
                workspace: true,
                transports: vec![McpTransport::StdioBridge, McpTransport::Http],
                remote_headers: true,
                isolation: McpIsolation::Full,
                launch_identity: true,
                hub: true,
            },
            skills: SkillsInjection {
                mount: SkillMount::ProjectFile,
                prompt_fallback: false,
                native_sources: vec![NativeSkillSource::Codex],
            },
            runtimes: InjectionRuntimes {
                wsl: RuntimeInjection {
                    launch: true,
                    mcp: RuntimeSupport::Partial,
                    skills: RuntimeSupport::Full,
                },
                ssh: RuntimeInjection {
                    launch: true,
                    mcp: RuntimeSupport::None,
                    skills: RuntimeSupport::None,
                },
            },
        }
    }

    fn global_skills_dir(&self) -> Option<std::path::PathBuf> {
        dirs::home_dir().map(|h| h.join(".codex").join("skills"))
    }

    fn project_hooks(&self) -> Vec<ProjectHookDefinition> {
        HOOK_DEFS
            .iter()
            .map(|def| ProjectHookDefinition {
                name: def.name.to_string(),
                label: def.label.to_string(),
            })
            .collect()
    }

    fn get_project_hook_statuses(&self, project_path: &Path) -> Result<Vec<ProjectHookStatus>> {
        if let Some(reason) = Self::project_unsupported_reason(project_path) {
            return Ok(Self::unsupported_statuses(&reason));
        }

        let hooks_json = Self::read_hooks_json(project_path)?;
        Ok(HOOK_DEFS
            .iter()
            .map(|def| ProjectHookStatus {
                name: def.name.to_string(),
                label: def.label.to_string(),
                enabled: if def.supported {
                    Self::hook_enabled_in_json(&hooks_json, def)
                } else {
                    false
                },
                supported: def.supported,
                reason: def.reason.map(ToOwned::to_owned),
            })
            .collect())
    }

    fn sync_project_hooks(
        &self,
        project_path: &Path,
        hook_binary_path: Option<&Path>,
        desired: &HashMap<String, bool>,
    ) -> Result<()> {
        self.sync_project_hooks_inner(project_path, hook_binary_path, desired, false)
    }

    fn project_hooks_need_command_upgrade(&self, project_path: &Path) -> Result<bool> {
        let hooks_path = Self::hooks_path(project_path);
        if !hooks_path.exists() {
            return Ok(false);
        }

        let hooks_json = Self::read_hooks_json(project_path)?;
        Ok(hooks_json
            .get("hooks")
            .and_then(serde_json::Value::as_object)
            .into_iter()
            .flat_map(|hooks| hooks.values())
            .filter_map(serde_json::Value::as_array)
            .flatten()
            .filter_map(|entry| entry.get("hooks").and_then(serde_json::Value::as_array))
            .flatten()
            .filter_map(|hook| hook.get("command").and_then(serde_json::Value::as_str))
            .any(|command| {
                (command.contains(HOOK_BINARY_NAME) || command.contains(LEGACY_HOOK_BINARY_NAME))
                    && !is_guarded_hook_command(command)
            }))
    }

    fn cleanup_project_hooks(&self, project_path: &Path) -> Result<Vec<PathBuf>> {
        let hooks_path = Self::hooks_path(project_path);
        if !hooks_path.exists() {
            return Ok(Vec::new());
        }

        let mut hooks_json = Self::read_hooks_json(project_path)?;
        let Some(hooks_obj) = hooks_json
            .as_object_mut()
            .and_then(|root| root.get_mut("hooks"))
            .and_then(serde_json::Value::as_object_mut)
        else {
            return Ok(Vec::new());
        };

        let mut changed = false;
        for entries in hooks_obj
            .values_mut()
            .filter_map(serde_json::Value::as_array_mut)
        {
            let old_len = entries.len();
            entries.retain(|entry| !Self::is_ccpanes_hook_entry(entry));
            changed |= entries.len() != old_len;
        }
        hooks_obj.retain(|_, value| {
            value
                .as_array()
                .map(|items| !items.is_empty())
                .unwrap_or(true)
        });

        if !changed {
            return Ok(Vec::new());
        }
        Self::write_hooks_json(project_path, &hooks_json)?;
        Ok(vec![hooks_path])
    }

    /// 三种运行时的差异只有四处：
    /// - MCP 与隔离片段由调用方生成（端点、要禁用的名字随机器不同）；
    /// - SSH 非 YOLO 用 `--full-auto`（自动批准但仍受沙箱约束），YOLO 换成绕过审批与沙箱的
    ///   参数——后者已蕴含 full-auto，有意不叠加；
    /// - SSH 不注入标题 / 屏幕模式 / 轻量覆盖，沿用远端自己的 TUI 设置；
    /// - `-C`：WSL 总是传启动目录，本机只有 fork 时传。
    fn launch_args(&self, input: &LaunchArgsInput<'_>) -> Result<LaunchArgs> {
        let options = input.adapter_options;
        let ssh = input.runtime == LaunchRuntime::Ssh;
        let mut args = Vec::new();
        let mut env = HashMap::new();

        if ssh && input.yolo_mode {
            Self::push_yolo_mode_arg(&mut args);
        } else if ssh {
            args.push("--full-auto".to_string());
        }
        push_model(&mut args, input);
        Self::push_provider_overrides(&mut args, &mut env, input.provider);
        // 分层原生配置（中转站片段 ← 运行配置片段，已在 core 深合并并拍平成叶子）。
        // 托管键（路由 / MCP / model / effort / yolo）不会出现在这里，由下面各自注入。
        args.extend(crate::native_codex_config_args(options));
        args.extend(input.mcp_args.iter().cloned());
        if let Some(prompt) = input.append_system_prompt {
            Self::push_developer_instructions_override(&mut args, prompt);
        }
        args.extend(input.mcp_isolation_args.iter().cloned());

        if !ssh {
            // 标题带 thread-id：resume 与新会话都注入（resume 后活跃线程 id 同样经标题回报）
            Self::push_terminal_title_override(&mut args);
            // 屏幕模式：托管会话默认 fullscreen，`adapterOptions.screenMode` 可覆盖
            Self::push_screen_mode_override(&mut args, options);
            // 轻量 / 低配（[performance] 经 options 下发；缺键不注入）
            Self::push_tui_perf_overrides(&mut args, options);
        }
        // effort → `-c model_reasoning_effort=<v>`（max 映射 xhigh）。
        // `-c` 是全局 flag，必须在 resume 子命令之前。
        if let Some(effort) = crate::effort_from_options(options)
            .and_then(|effort| crate::codex_reasoning_effort(&effort))
        {
            push_flag(&mut args, "-c", format!("model_reasoning_effort={effort}"));
        }
        if input.yolo_mode && !ssh {
            Self::push_yolo_mode_arg(&mut args);
        }
        // extraArgs 追加在 resume 子命令 / positional prompt 之前
        args.extend(crate::extra_args_from_options(options));

        let forks = crate::fork_source(options, input.resume_id)?.is_some();
        match input.runtime {
            LaunchRuntime::Local if forks => {
                let cwd = options
                    .get("forkCwd")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(input.workspace_path.unwrap_or(input.project_path));
                push_flag(&mut args, "-C", cwd);
            }
            LaunchRuntime::Wsl if !input.launch_dir.is_empty() => {
                push_flag(&mut args, "-C", input.launch_dir);
            }
            LaunchRuntime::Local | LaunchRuntime::Wsl | LaunchRuntime::Ssh => {}
        }
        crate::push_codex_session_args(&mut args, options, input.resume_id)?;
        // [PROMPT] 位置参数（必须在所有 --option 之后）
        args.extend(input.initial_prompt.map(str::to_string));

        let mut unsupported = vec![LaunchOption::Verbose, LaunchOption::MaxTurns];
        if ssh {
            unsupported.push(LaunchOption::ScreenMode);
        }
        Ok(LaunchArgs {
            args,
            env: env.into_iter().collect(),
            dropped: input.dropped(&unsupported),
        })
    }

    fn build_command(&self, ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        // 不隔离 CODEX_HOME：Codex 直接使用真实 ~/.codex（与 Claude 一致），
        // 这样 `codex resume <id>` 能命中真实 sessions、ccswitch 换 provider 后历史不丢。
        // MCP 隔离改由 per-launch `-c` override 完成（见下），无需复制/sanitize home。
        // 一次性把历史遗留的隔离会话救回真实 home（带 marker，幂等、best-effort）。
        Self::migrate_legacy_isolated_sessions();
        Self::migrate_stale_global_ccpanes_mcp_config(&ctx.data_dir);
        Self::ensure_yolo_local_project_trust(ctx);

        let mut input = LaunchArgsInput::local(ctx);
        // MCP 注入使用 Codex 的 per-launch -c override，避免写入用户全局 config.toml。
        if ctx.skip_mcp {
            info!(
                session_id = %ctx.session_id,
                "codex: skip_mcp=true, skipping Codex MCP overrides"
            );
            Self::push_mcp_enabled_override(&mut input.mcp_args, "ccpanes", false);
        } else {
            self.push_mcp_overrides(&mut input.mcp_args, ctx);
        }
        Self::push_mcp_isolation_overrides(&mut input.mcp_isolation_args, ctx);

        // CC-Panes 技能（内置 + 工作空间）：链接进启动目录的 `.agents/skills/`，不写 ~/.codex
        Self::link_project_skills(ctx);

        let launch = build_launch_args(self, &ctx.session_id, &input)?;
        let (command, args) = ctx.resolve_launch(&self.info.executable, launch.args)?;
        let env_inject = launch.env.into_iter().collect();

        info!(
            session_id = %ctx.session_id,
            command = %command,
            resume_id = ?ctx.resume_id,
            args = ?crate::redact_args_for_log(&args),
            "codex: build_command result"
        );

        Ok(CliCommandResult {
            command,
            args,
            env_remove: vec![],
            env_inject,
        })
    }

    // ============ cc-pane 抽象事件映射 ============
    //
    // 只映射实测过载荷的事件（0.177.4），其余返回 None，由前端展示 unsupported_reason。

    fn terminal_state(&self) -> Option<crate::TerminalStateProtocol> {
        Some(crate::TerminalStateProtocol {
            app: "codex",
            accepts_untagged: false,
        })
    }

    fn project_hook_default_enabled(&self, hook_name: &str) -> bool {
        HOOK_DEFS
            .iter()
            .find(|def| def.name == hook_name)
            .is_none_or(|def| def.default_enabled)
    }

    fn decode_hook(&self, payload: &serde_json::Value) -> crate::HookInfo {
        use crate::hook_turn::text_field;
        crate::HookInfo {
            prompt: text_field(payload, &["prompt"]),
            prompt_id: None,
            transcript_path: text_field(payload, &["transcript_path"]),
            last_reply: text_field(payload, &["last_assistant_message"]),
            ..crate::HookInfo::default()
        }
        .with_claude_style_tool(payload)
    }

    fn map_cc_pane_event(&self, event: &CcPaneEvent) -> Option<NativeHookBinding> {
        match event {
            CcPaneEvent::SessionInit => {
                Some(NativeHookBinding::new("SessionStart", Some("startup"), 10))
            }
            CcPaneEvent::SessionResume => {
                Some(NativeHookBinding::new("SessionStart", Some("resume"), 10))
            }
            CcPaneEvent::ToolAfter(matcher) => Some(NativeHookBinding::new(
                "PostToolUse",
                self.render_cc_pane_tool_matcher(matcher).as_deref(),
                5,
            )),
            CcPaneEvent::PromptBefore => Some(NativeHookBinding::new("UserPromptSubmit", None, 5)),
            CcPaneEvent::TurnEnd => Some(NativeHookBinding::new("Stop", None, 5)),
            _ => None,
        }
    }

    fn unsupported_cc_pane_event_reason(&self, event: &CcPaneEvent) -> Option<&'static str> {
        match event {
            CcPaneEvent::SessionInit
            | CcPaneEvent::SessionResume
            | CcPaneEvent::ToolAfter(_)
            | CcPaneEvent::PromptBefore
            | CcPaneEvent::TurnEnd => None,
            _ => Some(CC_PANE_EVENT_UNSUPPORTED),
        }
    }

    fn render_cc_pane_tool_matcher(&self, matcher: &ToolMatcher) -> Option<String> {
        // Codex matcher 与 Claude 类似（精确匹配 / `|` 分隔），细粒度 path_glob /
        // bash_cmd_prefix 留给 hook 子命令在 stdin 解析阶段判断。
        let tool_str = match matcher.tool {
            ToolKind::Any => return None,
            ToolKind::Bash => "Bash",
            ToolKind::Write => "Write",
            ToolKind::Edit => "Edit",
            ToolKind::Read => "Read",
            ToolKind::Custom => return None,
        };
        Some(tool_str.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[cfg(windows)]
    #[test]
    fn wsl_migration_attempt_guard_is_once_per_distro() {
        // 用测试独有的 distro 名，避免与同进程其他测试互相污染进程级静态
        let d1 = format!("test-distro-{}", std::process::id());
        let d2 = format!("{d1}-other");

        assert!(!CodexAdapter::wsl_migration_already_attempted(&d1));
        assert!(CodexAdapter::wsl_migration_already_attempted(&d1));
        // 不同 distro 互不影响
        assert!(!CodexAdapter::wsl_migration_already_attempted(&d2));
        assert!(CodexAdapter::wsl_migration_already_attempted(&d2));
    }

    fn test_context(executable_override: Option<&str>) -> CliAdapterContext {
        CliAdapterContext {
            session_id: "test-session".to_string(),
            project_path: "/tmp/project".to_string(),
            workspace_path: None,
            provider: None,
            executable_override: executable_override.map(str::to_string),
            adapter_options: Default::default(),
            resume_id: Some("thread-123".to_string()),
            issued_session_id: None,
            skip_mcp: true,
            skip_ccpanes_mcp: false,
            yolo_mode: false,
            append_system_prompt: None,
            initial_prompt: Some("hello".to_string()),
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

    #[cfg(not(windows))]
    #[test]
    fn sync_project_hooks_writes_codex_config_and_reports_degraded_status() {
        let dir = tempdir().unwrap();
        let project_path = dir.path();
        let hook_binary = project_path.join("cc-panes-cli-hook");
        fs::write(&hook_binary, b"hook").unwrap();

        let adapter = CodexAdapter::new();
        let desired = HashMap::from([("session-inject".to_string(), true)]);

        adapter
            .sync_project_hooks(project_path, Some(&hook_binary), &desired)
            .unwrap();

        let config = fs::read_to_string(project_path.join(".codex").join("config.toml")).unwrap();
        let hooks = fs::read_to_string(project_path.join(".codex").join("hooks.json")).unwrap();
        assert!(hooks.contains("if [ -x"));

        // codex_hooks 是否写入取决于 host codex 版本（版本门控）；integration 测试只断言
        // 版本无关的 hooks=true，版本门控行为由 apply_hooks_feature_keys 单测覆盖。
        assert!(config.contains("hooks = true"));
        assert!(hooks.contains("SessionStart"));
        assert!(hooks.contains("session-init"));

        let statuses = adapter.get_project_hook_statuses(project_path).unwrap();
        let session = statuses
            .iter()
            .find(|status| status.name == "session-inject")
            .unwrap();
        let plan = statuses
            .iter()
            .find(|status| status.name == "plan-archive")
            .unwrap();
        assert!(session.enabled);
        assert!(session.supported);
        // 0.12.22：PostToolUse 已翻开（台账记录 Bash 命令），hooks.json 里必须出现。
        assert!(plan.supported);
        assert!(plan.enabled);
        assert!(plan.reason.is_none());
        assert!(hooks.contains("PostToolUse"));
        assert!(hooks.contains("tool-after"));
        assert!(!hooks.contains("Loading CC-Panes context"));
    }

    #[test]
    fn skip_ccpanes_mcp_disables_ccpanes_but_keeps_shared_overrides() {
        let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
        ctx.skip_mcp = false;
        ctx.skip_ccpanes_mcp = true;
        ctx.orchestrator_port = Some(37123);
        ctx.orchestrator_token = Some("fixture-token".into());
        ctx.shared_mcp_urls
            .insert("shared".into(), "http://127.0.0.1:3101/mcp".into());
        let args = CodexAdapter::new().build_command(&ctx).unwrap().args;
        assert!(args
            .iter()
            .any(|arg| arg == "mcp_servers.ccpanes.enabled=false"));
        assert!(!args.iter().any(|arg| arg.contains("fixture-token")));
        assert!(args
            .iter()
            .any(|arg| arg.starts_with("mcp_servers.shared.url=")));
    }

    #[test]
    fn build_command_uses_executable_override() {
        let adapter = CodexAdapter::new();
        let ctx = test_context(Some("/opt/codex-next/bin/codex"));

        let result = adapter.build_command(&ctx).unwrap();

        assert_eq!(result.command, "/opt/codex-next/bin/codex");
        assert!(result
            .args
            .windows(2)
            .any(|pair| pair[0] == "resume" && pair[1] == "thread-123"));
        assert_eq!(result.args.last().map(String::as_str), Some("hello"));
    }

    #[test]
    fn build_command_injects_model_before_resume_subcommand() {
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
        ctx.adapter_options
            .insert("__ccpanesModelId".to_string(), serde_json::json!("gpt-5.4"));

        let result = adapter.build_command(&ctx).unwrap();

        let model_pos = result
            .args
            .windows(2)
            .position(|pair| pair[0] == "--model" && pair[1] == "gpt-5.4")
            .expect("model argument present");
        let resume_pos = result
            .args
            .iter()
            .position(|arg| arg == "resume")
            .expect("resume subcommand present");
        assert!(model_pos < resume_pos);
    }

    #[test]
    fn build_command_injects_native_config_leaves_before_resume_subcommand() {
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
        ctx.adapter_options.insert(
            crate::NATIVE_CODEX_CONFIG_OPTION.to_string(),
            serde_json::json!([
                "service_tier=\"fast\"",
                "model_context_window=400000",
                "not-a-pair"
            ]),
        );

        let result = adapter.build_command(&ctx).unwrap();

        let tier_pos = result
            .args
            .windows(2)
            .position(|pair| pair[0] == "-c" && pair[1] == "service_tier=\"fast\"")
            .expect("native config leaf present");
        assert!(result
            .args
            .windows(2)
            .any(|pair| pair[0] == "-c" && pair[1] == "model_context_window=400000"));
        assert!(!result.args.iter().any(|arg| arg == "not-a-pair"));
        let resume_pos = result
            .args
            .iter()
            .position(|arg| arg == "resume")
            .expect("resume subcommand present");
        assert!(tier_pos < resume_pos);
    }

    #[test]
    fn build_command_selects_explicit_open_ai_provider() {
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("codex-test"));
        ctx.provider = Some(crate::CliProvider {
            id: "provider/ai".to_string(),
            name: "ai".to_string(),
            provider_type: "open_ai".to_string(),
            api_key: Some("secret-provider-key".to_string()),
            base_url: Some("https://provider.example/v1".to_string()),
            ..Default::default()
        });

        let result = adapter.build_command(&ctx).unwrap();

        assert!(result
            .args
            .iter()
            .any(|arg| { arg == "model_provider=\"ccpanes_provider_ai\"" }));
        assert!(result.args.iter().any(|arg| {
            arg == "model_providers.ccpanes_provider_ai.base_url=\"https://provider.example/v1\""
        }));
        assert!(result.args.iter().any(|arg| {
            arg == "model_providers.ccpanes_provider_ai.env_key=\"CCPANES_CODEX_API_KEY\""
        }));
        assert!(result
            .args
            .iter()
            .any(|arg| { arg == "model_providers.ccpanes_provider_ai.wire_api=\"responses\"" }));
        assert_eq!(
            result
                .env_inject
                .get("CCPANES_CODEX_API_KEY")
                .map(String::as_str),
            Some("secret-provider-key")
        );
        assert!(!result
            .args
            .iter()
            .any(|arg| arg.contains("secret-provider-key")));
    }

    #[test]
    fn build_command_turns_off_analytics_only_when_asked() {
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("codex-test"));
        let provider = crate::CliProvider {
            id: "relay".to_string(),
            name: "relay".to_string(),
            provider_type: "local_gateway".to_string(),
            api_key: Some("k".to_string()),
            disable_telemetry: true,
            ..Default::default()
        };
        ctx.provider = Some(provider.clone());
        let on = adapter.build_command(&ctx).unwrap();
        let pos = on
            .args
            .iter()
            .position(|arg| arg == CODEX_ANALYTICS_OFF)
            .expect("analytics override present (any provider type)");
        assert_eq!(on.args[pos - 1], "-c");

        ctx.provider = Some(crate::CliProvider {
            disable_telemetry: false,
            ..provider
        });
        let off = adapter.build_command(&ctx).unwrap();
        assert!(!off.args.iter().any(|arg| arg.starts_with("analytics.")));
        ctx.provider = None;
        let none = adapter.build_command(&ctx).unwrap();
        assert!(!none.args.iter().any(|arg| arg.starts_with("analytics.")));
    }

    #[test]
    fn build_command_leaves_login_account_without_key_or_endpoint_to_codex_own_login() {
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("codex-test"));
        ctx.provider = Some(crate::CliProvider {
            id: "provider/ai".to_string(),
            name: "ai".to_string(),
            provider_type: "open_ai".to_string(),
            config_dir: Some("/accounts/codex-work".to_string()),
            ..Default::default()
        });

        let result = adapter.build_command(&ctx).unwrap();

        assert!(!result
            .args
            .iter()
            .any(|arg| arg.starts_with("model_provider")));
        assert!(!result.env_inject.contains_key("CCPANES_CODEX_API_KEY"));
    }

    fn login_account_context(account_dir: &Path) -> CliAdapterContext {
        let mut ctx = test_context(Some("codex-test"));
        ctx.provider = Some(crate::CliProvider {
            id: "openai".to_string(),
            name: "OpenAI".to_string(),
            provider_type: "open_ai".to_string(),
            config_dir: Some(account_dir.to_string_lossy().into_owned()),
            ..Default::default()
        });
        ctx
    }

    /// 会话用了登录账号：Codex 主目录以账号目录为准，不看 CC-Panes 进程自己的环境。
    #[test]
    fn login_account_session_resolves_codex_home_to_the_account_dir() {
        let account = tempdir().unwrap();
        let ctx = login_account_context(account.path());

        assert_eq!(
            CodexAdapter::codex_home(&ctx),
            Some(account.path().to_path_buf())
        );
        // 没有登录账号时退回进程环境 / ~/.codex。
        assert_eq!(
            CodexAdapter::codex_home(&test_context(None)),
            CodexAdapter::real_codex_home()
        );
    }

    /// MCP 隔离枚举的是账号目录里的 config.toml（Codex 这次实际加载的那份）。
    #[test]
    fn login_account_session_enumerates_mcp_servers_from_the_account_config() {
        let account = tempdir().unwrap();
        fs::write(
            account.path().join("config.toml"),
            "[mcp_servers.account-only]\ncommand = \"x\"\n",
        )
        .unwrap();
        let mut ctx = login_account_context(account.path());
        ctx.skip_mcp = false;
        ctx.disable_unlisted_mcp_servers = true;

        let result = CodexAdapter::new().build_command(&ctx).unwrap();

        assert!(
            result
                .args
                .iter()
                .any(|arg| arg == "mcp_servers.account-only.enabled=false"),
            "unlisted server from the account config must be disabled: {:?}",
            result.args
        );
    }

    /// 只有一个 `CODEX_HOME`：适配器自己不往子进程环境里写它（账号目录由供应商解析层
    /// 作为环境变量注入），也不把它塞进命令行参数。
    #[test]
    fn login_account_session_never_injects_a_second_codex_home() {
        let account = tempdir().unwrap();
        let mut ctx = login_account_context(account.path());
        ctx.skip_mcp = false;
        ctx.skill_mount_paths = vec![account.path().join("skill").to_string_lossy().into_owned()];

        let result = CodexAdapter::new().build_command(&ctx).unwrap();

        assert!(!result.env_inject.contains_key("CODEX_HOME"));
        assert!(!result.env_remove.iter().any(|key| key == "CODEX_HOME"));
        assert!(!result.args.iter().any(|arg| arg.contains("CODEX_HOME")));
    }

    /// YOLO 信任预写落在账号目录的 config.toml 上；它是指向默认目录的链接时写原件，
    /// 链接本身保留（设置继续共享）。
    #[cfg(unix)]
    #[test]
    fn login_account_trust_prewrite_writes_through_the_shared_config_link() {
        let default_home = tempdir().unwrap();
        let account = tempdir().unwrap();
        let shared = default_home.path().join("config.toml");
        fs::write(&shared, "model = \"gpt-5\"\n").unwrap();
        let link = account.path().join("config.toml");
        std::os::unix::fs::symlink(&shared, &link).unwrap();
        let mut ctx = login_account_context(account.path());
        ctx.yolo_mode = true;
        let data = tempdir().unwrap();
        ctx.data_dir = data.path().to_path_buf();

        CodexAdapter::ensure_yolo_local_project_trust(&ctx);

        // 备份落在原件旁边，并登记为我们写的（卸载时可删）。
        let backup = default_home.path().join("config.toml.bak");
        assert!(crate::config_backup::remove_own_backup(data.path(), &backup).unwrap());

        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the shared config link must survive the write"
        );
        let written = fs::read_to_string(&shared).unwrap();
        assert!(written.contains("trust_level"), "{written}");
        assert!(written.contains("model = \"gpt-5\""));
    }

    #[test]
    fn build_command_honors_chat_wire_api_override() {
        // issue #46：只实现 /chat/completions 的中转需要能覆盖 wire_api
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("codex-test"));
        ctx.provider = Some(crate::CliProvider {
            id: "provider/ai".to_string(),
            name: "ai".to_string(),
            provider_type: "open_ai".to_string(),
            api_key: Some("secret-provider-key".to_string()),
            base_url: Some("https://provider.example/v1".to_string()),
            codex_wire_api: Some("chat".to_string()),
            ..Default::default()
        });

        let result = adapter.build_command(&ctx).unwrap();

        assert!(result
            .args
            .iter()
            .any(|arg| { arg == "model_providers.ccpanes_provider_ai.wire_api=\"chat\"" }));
        assert!(!result
            .args
            .iter()
            .any(|arg| { arg == "model_providers.ccpanes_provider_ai.wire_api=\"responses\"" }));
    }

    #[test]
    fn build_command_leaves_local_codex_provider_untouched_without_selection() {
        let adapter = CodexAdapter::new();
        let ctx = test_context(Some("codex-test"));

        let result = adapter.build_command(&ctx).unwrap();

        assert!(!result
            .args
            .iter()
            .any(|arg| arg.starts_with("model_provider=")));
        assert!(!result.env_inject.contains_key("CCPANES_CODEX_API_KEY"));
    }

    #[test]
    fn sync_project_hooks_for_wsl_launch_writes_wsl_command() {
        let dir = tempdir().unwrap();
        let project_path = dir.path();
        let hook_binary = PathBuf::from(
            "/mnt/c/Users/wuxiran/AppData/Local/cc-panes/binaries/cc-panes-cli-hook.exe",
        );

        let adapter = CodexAdapter::new();
        let desired = HashMap::from([("session-inject".to_string(), true)]);

        adapter
            .sync_project_hooks_for_wsl_launch(project_path, &hook_binary, &desired)
            .unwrap();

        let config = fs::read_to_string(project_path.join(".codex").join("config.toml")).unwrap();
        let hooks = fs::read_to_string(project_path.join(".codex").join("hooks.json")).unwrap();
        assert!(hooks.contains("if [ -x"));

        // 见上：codex_hooks 受 host codex 版本门控，integration 测试只断言 hooks=true。
        assert!(config.contains("hooks = true"));
        assert!(hooks.contains("/mnt/c/Users/wuxiran"));
        assert!(hooks.contains("session-init"));
    }

    /// 默认不写提交 / 结束两个 hook（写了会触发 Codex 的信任界面）；打开才写，关掉就删。
    #[test]
    fn turn_hooks_are_opt_in() {
        let dir = tempdir().unwrap();
        let adapter = CodexAdapter::new();
        let binary = PathBuf::from("/opt/cc-panes-cli-hook");
        let sync = |desired: HashMap<String, bool>| {
            adapter
                .sync_project_hooks_for_wsl_launch(dir.path(), &binary, &desired)
                .unwrap();
            CodexAdapter::read_hooks_json(dir.path()).unwrap()["hooks"].clone()
        };
        let hooks = sync(HashMap::new());
        assert!(hooks["SessionStart"].is_array());
        assert!(hooks["UserPromptSubmit"].is_null() && hooks["Stop"].is_null());

        let hooks = sync(HashMap::from([
            ("prompt-submit".to_string(), true),
            ("turn-end".to_string(), true),
        ]));
        assert!(hooks["UserPromptSubmit"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains("prompt-before"));
        assert!(hooks["Stop"][0]["matcher"].is_null());

        let hooks = sync(HashMap::from([("turn-end".to_string(), false)]));
        assert!(hooks["Stop"].is_null());
        assert!(!adapter.project_hook_default_enabled("turn-end"));
        assert!(adapter.project_hook_default_enabled("session-inject"));
    }

    #[test]
    fn cleanup_project_hooks_removes_only_ccpanes_entries() {
        let dir = tempdir().unwrap();
        let hooks_path = dir.path().join(".codex").join("hooks.json");
        fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
        fs::write(
            &hooks_path,
            serde_json::to_string_pretty(&serde_json::json!({
                "hooks": {
                    "SessionStart": [
                        {
                            "matcher": "startup|resume",
                            "hooks": [{"type": "command", "command": "\"/opt/cc-panes-cli-hook\" session-init"}]
                        },
                        {
                            "matcher": "startup",
                            "hooks": [{"type": "command", "command": "user-context-hook"}]
                        }
                    ]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let changed = CodexAdapter::new()
            .cleanup_project_hooks(dir.path())
            .unwrap();

        assert_eq!(changed, vec![hooks_path.clone()]);
        let content = fs::read_to_string(hooks_path).unwrap();
        assert!(!content.contains("cc-panes-cli-hook"));
        assert!(content.contains("user-context-hook"));
    }

    #[test]
    fn apply_hooks_feature_keys_version_gated() {
        // hooks_only=true（Codex >= 0.135）：写新 hooks 键并清除已废弃的 codex_hooks。
        let mut table = toml::value::Table::new();
        table.insert("codex_hooks".to_string(), toml::Value::Boolean(true));
        CodexAdapter::apply_hooks_feature_keys(&mut table, true);
        assert_eq!(table.get("hooks"), Some(&toml::Value::Boolean(true)));
        assert!(
            table.get("codex_hooks").is_none(),
            "legacy codex_hooks must be cleared on Codex >= 0.135"
        );

        // hooks_only=false（旧版 / 版本探测失败）：双写，旧 Codex 不丢 hook。
        let mut table = toml::value::Table::new();
        CodexAdapter::apply_hooks_feature_keys(&mut table, false);
        assert_eq!(table.get("hooks"), Some(&toml::Value::Boolean(true)));
        assert_eq!(table.get("codex_hooks"), Some(&toml::Value::Boolean(true)));
    }

    #[test]
    fn parse_codex_version_extracts_major_minor() {
        assert_eq!(
            CodexAdapter::parse_codex_version("codex-cli 0.136.0"),
            Some((0, 136))
        );
        assert_eq!(
            CodexAdapter::parse_codex_version("codex 0.135.0\n"),
            Some((0, 135))
        );
        assert_eq!(
            CodexAdapter::parse_codex_version("0.134.2 (build abc)"),
            Some((0, 134))
        );
        assert_eq!(CodexAdapter::parse_codex_version("no version here"), None);
    }

    #[cfg(windows)]
    #[test]
    fn project_hooks_report_windows_unsupported_reason() {
        let dir = tempdir().unwrap();
        let project_path = dir.path();
        let hook_binary = project_path.join("cc-panes-cli-hook");
        fs::write(&hook_binary, b"hook").unwrap();

        let adapter = CodexAdapter::new();
        let desired = HashMap::from([("session-inject".to_string(), true)]);

        let err = adapter
            .sync_project_hooks(project_path, Some(&hook_binary), &desired)
            .unwrap_err();
        assert_eq!(err.to_string(), TOOL_UNSUPPORTED_ON_WINDOWS);

        let statuses = adapter.get_project_hook_statuses(project_path).unwrap();
        assert!(statuses.iter().all(|status| !status.enabled));
        assert!(statuses.iter().all(|status| !status.supported));
        assert!(statuses
            .iter()
            .all(|status| status.reason.as_deref() == Some(TOOL_UNSUPPORTED_ON_WINDOWS)));
    }

    #[cfg(not(windows))]
    #[test]
    fn get_project_hook_statuses_reports_dot_codex_file_conflict() {
        let dir = tempdir().unwrap();
        let project_path = dir.path();
        fs::write(project_path.join(".codex"), b"conflict").unwrap();

        let adapter = CodexAdapter::new();
        let statuses = adapter.get_project_hook_statuses(project_path).unwrap();

        assert!(statuses.iter().all(|status| !status.supported));
        assert!(statuses
            .iter()
            .all(|status| status.reason.as_deref() == Some(DOT_CODEX_FILE_CONFLICT)));
    }

    #[test]
    fn mcp_overrides_use_codex_toml_dotted_keys() {
        let mut args = Vec::new();

        CodexAdapter::push_mcp_url_override(&mut args, "context 7", "http://127.0.0.1:3100/mcp");
        CodexAdapter::push_mcp_enabled_override(&mut args, "ccpanes", false);

        assert_eq!(
            args,
            vec![
                "-c",
                "mcp_servers.\"context 7\".url=\"http://127.0.0.1:3100/mcp\"",
                "-c",
                "mcp_servers.ccpanes.enabled=false",
            ]
        );
    }

    #[test]
    fn workspace_mcp_servers_expand_to_dotted_overrides_and_respect_policy() {
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("/opt/codex"));
        ctx.skip_mcp = false;
        ctx.orchestrator_port = Some(37123);
        ctx.orchestrator_token = Some("t".to_string());
        ctx.workspace_mcp_servers = std::collections::BTreeMap::from([
            (
                "fetch".to_string(),
                serde_json::json!({"command": "npx", "args": ["-y", "fetch"], "env": {"API_KEY": "k"}}),
            ),
            (
                "remote".to_string(),
                serde_json::json!({"type": "http", "url": "https://x/mcp"}),
            ),
            ("broken".to_string(), serde_json::json!({"env": {}})),
            // 同名 shared 优先，工作空间条目不展开
            ("dup".to_string(), serde_json::json!({"command": "local"})),
        ]);
        ctx.shared_mcp_urls
            .insert("dup".to_string(), "http://127.0.0.1:1/mcp".to_string());

        let mut args = Vec::new();
        adapter.push_mcp_overrides(&mut args, &ctx);
        let joined = args.join("\n");
        assert!(joined.contains("mcp_servers.fetch.command=\"npx\""));
        assert!(joined.contains("mcp_servers.fetch.args=[\"-y\", \"fetch\"]"));
        assert!(joined.contains("mcp_servers.fetch.env={API_KEY = \"k\"}"));
        assert!(joined.contains("mcp_servers.fetch.enabled=true"));
        assert!(joined.contains("mcp_servers.remote.url=\"https://x/mcp\""));
        assert!(!joined.contains("mcp_servers.broken"));
        assert!(!joined.contains("mcp_servers.dup.command"));
        assert!(joined.contains("mcp_servers.dup.url=\"http://127.0.0.1:1/mcp\""));

        // 隔离模式：只放行 allowed 里的名字
        ctx.disable_unlisted_mcp_servers = true;
        ctx.allowed_mcp_server_ids = vec!["remote".to_string()];
        let mut args = Vec::new();
        adapter.push_mcp_overrides(&mut args, &ctx);
        let joined = args.join("\n");
        assert!(!joined.contains("mcp_servers.fetch."));
        assert!(joined.contains("mcp_servers.remote.url="));
    }

    #[test]
    fn ccpanes_mcp_overrides_omit_bearer_env_var() {
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("/opt/codex"));
        ctx.skip_mcp = false;
        ctx.resume_id = None;
        ctx.orchestrator_port = Some(37123);
        ctx.orchestrator_token = Some("secret-token".to_string());
        ctx.launch_id = Some("launch-1".to_string());

        let mut args = Vec::new();
        adapter.push_mcp_overrides(&mut args, &ctx);

        assert!(args.iter().any(|arg| arg
            == "mcp_servers.ccpanes.url=\"http://127.0.0.1:37123/mcp?token=secret-token&launchId=launch-1\""));
        assert!(args
            .iter()
            .any(|arg| arg == "mcp_servers.ccpanes.enabled=true"));
        assert!(args
            .iter()
            .any(|arg| arg.starts_with("mcp_servers.ccpanes.enabled_tools=[")));
        assert!(args
            .iter()
            .any(|arg| arg.contains("\"dispatch_task\"") && arg.contains("enabled_tools=")));
        assert!(!args.iter().any(|arg| arg.contains("\"create_workspace\"")));
        assert!(!args.iter().any(|arg| arg.contains("bearer_token_env_var")));
    }

    #[test]
    fn yolo_launch_auto_approves_ccpanes_mcp_tools_only_when_ccpanes_is_configured() {
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("/opt/codex"));
        ctx.skip_mcp = false;
        ctx.resume_id = None;
        ctx.orchestrator_port = Some(37123);
        ctx.orchestrator_token = Some("secret-token".to_string());
        let approve = "mcp_servers.ccpanes.default_tools_approval_mode=\"approve\"";

        let mut default_args = Vec::new();
        adapter.push_mcp_overrides(&mut default_args, &ctx);
        assert!(!default_args.iter().any(|arg| arg == approve));

        ctx.yolo_mode = true;
        let mut yolo_args = Vec::new();
        adapter.push_mcp_overrides(&mut yolo_args, &ctx);
        let index = yolo_args.iter().position(|arg| arg == approve).unwrap();
        assert_eq!(yolo_args[index - 1], "-c");

        // Without a ccpanes transport, a lone approval key would be an invalid server entry.
        ctx.orchestrator_port = None;
        let mut no_server = Vec::new();
        adapter.push_mcp_overrides(&mut no_server, &ctx);
        assert!(!no_server
            .iter()
            .any(|arg| arg.contains("mcp_servers.ccpanes.")));
    }

    #[test]
    fn ccpanes_mcp_proxy_override_is_opt_in_and_precedes_resume() {
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("/opt/codex"));
        ctx.skip_mcp = false;
        ctx.launch_id = Some("launch/42".to_string());
        let dir = tempdir().unwrap();
        ctx.data_dir = dir.path().to_path_buf();
        // 代理命令必须是平台原生绝对路径（"/opt/..." 在 Windows 上不算绝对路径）
        let proxy_cmd = dir
            .path()
            .join("cc-panes-ctl")
            .to_string_lossy()
            .into_owned();
        ctx.adapter_options
            .insert("mcpProxyEnabled".to_string(), serde_json::json!(true));
        ctx.adapter_options
            .insert("mcpProxyCommand".to_string(), serde_json::json!(proxy_cmd));

        let result = adapter.build_command(&ctx).expect("build command");
        let command_pos = result
            .args
            .iter()
            .position(|arg| arg.contains("mcp_servers.ccpanes.command="))
            .expect("stdio command override");
        let args_override = result
            .args
            .iter()
            .find(|arg| arg.contains("mcp_servers.ccpanes.args="))
            .expect("stdio args override");
        let resume_pos = result
            .args
            .iter()
            .position(|arg| arg == "resume")
            .expect("resume");

        assert!(command_pos < resume_pos, "-c must precede resume");
        assert!(args_override.contains("mcp-proxy"));
        assert!(args_override.contains("launch/42"));
        assert!(!result
            .args
            .iter()
            .any(|arg| arg.contains("mcp_servers.ccpanes.url=")));
        assert!(!result.args.iter().any(|arg| arg.contains("secret-token")));
    }

    #[test]
    fn trust_prewrite_is_disabled_outside_yolo_mode() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        let original = "# user config\nmodel = \"gpt-5\"\n";
        fs::write(&config_path, original).unwrap();

        let changed = CodexAdapter::prewrite_trusted_projects_at(
            &config_path,
            &["/workspace/project".to_string()],
            false,
            None,
        )
        .unwrap();

        assert!(!changed);
        assert_eq!(fs::read_to_string(config_path).unwrap(), original);
    }

    #[test]
    fn trust_prewrite_is_idempotent_and_preserves_existing_toml() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        fs::write(
            &config_path,
            r#"# keep root comment
model = "gpt-5"

# keep project comment
[projects."/workspace/already-trusted"]
trust_level = "trusted"

[mcp_servers.fetch]
url = "https://example.com/mcp"
"#,
        )
        .unwrap();
        let trust_keys = vec![
            "/workspace/already-trusted".to_string(),
            "/workspace/new-project".to_string(),
        ];

        assert!(
            CodexAdapter::prewrite_trusted_projects_at(&config_path, &trust_keys, true, None)
                .unwrap()
        );
        let first_write = fs::read_to_string(&config_path).unwrap();
        assert!(
            !CodexAdapter::prewrite_trusted_projects_at(&config_path, &trust_keys, true, None)
                .unwrap()
        );
        let second_write = fs::read_to_string(&config_path).unwrap();

        assert_eq!(second_write, first_write);
        assert!(first_write.contains("# keep root comment"));
        assert!(first_write.contains("# keep project comment"));
        assert!(first_write.contains("[mcp_servers.fetch]"));
        let parsed = first_write.parse::<toml::Value>().unwrap();
        let projects = parsed
            .get("projects")
            .and_then(toml::Value::as_table)
            .unwrap();
        assert_eq!(projects.len(), 2);
        assert_eq!(
            projects["/workspace/new-project"]["trust_level"].as_str(),
            Some("trusted")
        );
    }

    #[test]
    fn trust_prewrite_serializes_windows_and_wsl_project_keys() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        let trust_keys = vec![
            r"D:\Work Trees\cc-book-wt-trust".to_string(),
            "/mnt/d/Work Trees/cc-book-wt-trust".to_string(),
        ];

        assert!(
            CodexAdapter::prewrite_trusted_projects_at(&config_path, &trust_keys, true, None)
                .unwrap()
        );

        let parsed = fs::read_to_string(config_path)
            .unwrap()
            .parse::<toml::Value>()
            .unwrap();
        let projects = parsed
            .get("projects")
            .and_then(toml::Value::as_table)
            .unwrap();
        for trust_key in trust_keys {
            assert_eq!(
                projects[&trust_key]["trust_level"].as_str(),
                Some("trusted")
            );
        }
    }

    #[test]
    fn trust_prewrite_preserves_explicit_untrusted_decision() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        fs::write(
            &config_path,
            "[projects.\"/workspace/project\"]\ntrust_level = \"untrusted\"\n",
        )
        .unwrap();

        assert!(!CodexAdapter::prewrite_trusted_projects_at(
            &config_path,
            &["/workspace/project".to_string()],
            true,
            None,
        )
        .unwrap());

        let parsed = fs::read_to_string(config_path)
            .unwrap()
            .parse::<toml::Value>()
            .unwrap();
        assert_eq!(
            parsed["projects"]["/workspace/project"]["trust_level"].as_str(),
            Some("untrusted")
        );
    }

    #[test]
    fn trust_prewrite_marks_entries_and_backs_up_existing_config() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        let original = "model = \"gpt-5\"\n";
        fs::write(&config_path, original).unwrap();

        assert!(CodexAdapter::prewrite_trusted_projects_at(
            &config_path,
            &["/workspace/project".to_string()],
            true,
            None,
        )
        .unwrap());

        let written = fs::read_to_string(&config_path).unwrap();
        assert!(
            written.contains("managed by cc-panes"),
            "trust entry must carry ownership marker: {written}"
        );
        // 首次改动前留底，且留的是改动前的原文
        let backup = fs::read_to_string(dir.path().join("config.toml.bak")).unwrap();
        assert_eq!(backup, original);

        // 再跑一次不重复备份（.bak 保留最早状态）
        assert!(!CodexAdapter::prewrite_trusted_projects_at(
            &config_path,
            &["/workspace/project".to_string()],
            true,
            None,
        )
        .unwrap());
        assert_eq!(
            fs::read_to_string(dir.path().join("config.toml.bak")).unwrap(),
            original
        );
    }

    #[test]
    fn cleanup_removes_only_marked_trust_entries() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        // 用户手写的 trust（无标记）+ CC-Panes 写入的 trust（经 prewrite 带标记）
        fs::write(
            &config_path,
            "[projects.\"/workspace/user-own\"]\ntrust_level = \"trusted\"\n",
        )
        .unwrap();
        assert!(CodexAdapter::prewrite_trusted_projects_at(
            &config_path,
            &["/workspace/ccpanes-added".to_string()],
            true,
            None,
        )
        .unwrap());

        assert!(CodexAdapter::remove_ccpanes_injections_at(&config_path).unwrap());

        let parsed = fs::read_to_string(&config_path)
            .unwrap()
            .parse::<toml::Value>()
            .unwrap();
        let projects = parsed
            .get("projects")
            .and_then(toml::Value::as_table)
            .unwrap();
        assert_eq!(
            projects["/workspace/user-own"]["trust_level"].as_str(),
            Some("trusted"),
            "user-owned trust must survive cleanup"
        );
        assert!(
            !projects.contains_key("/workspace/ccpanes-added"),
            "cc-panes trust entry must be removed entirely"
        );

        // 幂等：无残留可清时返回 false 且文件不动
        let before = fs::read_to_string(&config_path).unwrap();
        assert!(!CodexAdapter::remove_ccpanes_injections_at(&config_path).unwrap());
        assert_eq!(fs::read_to_string(&config_path).unwrap(), before);
    }

    #[test]
    fn wsl_trust_keys_follow_codex_worktree_gitdir_resolution() {
        let cwd = "/mnt/d/04_workspace_rust/cc-book-wt-trust";

        assert_eq!(
            CodexAdapter::wsl_project_trust_keys(
                cwd,
                Some("gitdir: D:/04_workspace_rust/cc-book/.git/worktrees/cc-book-wt-trust\n"),
            ),
            // 盘符 gitdir 先转成 WSL 视角，不再拼成 `{cwd}/D:/...` 的脏 key
            vec![
                cwd.to_string(),
                "/mnt/d/04_workspace_rust/cc-book".to_string(),
            ]
        );
        assert_eq!(
            CodexAdapter::wsl_project_trust_keys(
                cwd,
                Some("gitdir: \\\\wsl.localhost\\Ubuntu\\home\\u\\cc-book\\.git\\worktrees\\wt\n"),
            ),
            vec![cwd.to_string(), "/home/u/cc-book".to_string()]
        );
        assert_eq!(
            CodexAdapter::wsl_project_trust_keys(
                cwd,
                Some("gitdir: /mnt/d/04_workspace_rust/cc-book/.git/worktrees/cc-book-wt-trust\n",),
            ),
            vec![
                cwd.to_string(),
                "/mnt/d/04_workspace_rust/cc-book".to_string(),
            ]
        );
    }

    #[test]
    fn dirty_wsl_trust_keys_are_detected() {
        for dirty in [
            "/mnt/d/wt/D:/04_workspace_rust/cc-book",
            "/x/D:/y",
            "/x/D:",
            "/mnt/c/mnt/d",
            "/mnt/c/mnt/d/repo",
        ] {
            assert!(CodexAdapter::is_dirty_wsl_trust_key(dirty), "{dirty}");
        }
        for clean in [
            "/mnt/d/04_workspace_rust/cc-book",
            "/home/u/mnt/a/foo",
            "/home/u/repo",
            "/mnt/c",
            "/mnt/data/mnt/d",
        ] {
            assert!(!CodexAdapter::is_dirty_wsl_trust_key(clean), "{clean}");
        }
    }

    #[test]
    fn wsl_trust_keys_never_emit_dirty_keys() {
        // 相对 gitdir 解析出带盘符的路径时，护栏拦下，只保留 cwd 本身
        let keys = CodexAdapter::wsl_project_trust_keys(
            "/mnt/d/wt",
            Some("gitdir: ../x/D:/repo/.git/worktrees/wt\n"),
        );
        assert_eq!(keys, vec!["/mnt/d/wt".to_string()]);
    }

    #[test]
    fn cleanup_removes_only_marked_dirty_trust_keys_with_backup() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        fs::write(
            &config_path,
            r#"model = "gpt-5"

[projects."/mnt/d/wt/D:/04_workspace_rust/cc-book"]
trust_level = "trusted" # managed by cc-panes

[projects."/mnt/c/mnt/d"]
trust_level = "trusted"

[projects."/mnt/d/04_workspace_rust/cc-book"]
trust_level = "trusted" # managed by cc-panes
"#,
        )
        .unwrap();

        assert_eq!(
            CodexAdapter::cleanup_dirty_wsl_trust_keys_at(&config_path).unwrap(),
            1
        );
        let written = fs::read_to_string(&config_path).unwrap();
        assert!(!written.contains("/mnt/d/wt/D:/"));
        assert!(
            written.contains(r#"[projects."/mnt/c/mnt/d"]"#),
            "unmarked dirty key is kept"
        );
        assert!(written.contains(r#"[projects."/mnt/d/04_workspace_rust/cc-book"]"#));
        assert!(written.contains(r#"model = "gpt-5""#));

        let backups = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("config.toml.bak-")
            })
            .count();
        assert_eq!(backups, 1);

        // 幂等：再跑一次没有可删的，不再写文件、不再备份
        assert_eq!(
            CodexAdapter::cleanup_dirty_wsl_trust_keys_at(&config_path).unwrap(),
            0
        );
    }

    #[test]
    fn stale_global_ccpanes_config_is_removed_with_backup() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        fs::write(
            &config_path,
            r#"# keep root comment
model = "gpt-5"

[mcp_servers.fetch]
url = "http://127.0.0.1:3000/mcp"

# stale CC-Panes entry
[mcp_servers.ccpanes]
bearer_token_env_var = "CC_PANES_API_TOKEN"
url = "http://127.0.0.1:37123/mcp?token=redacted"
"#,
        )
        .unwrap();

        assert!(
            CodexAdapter::migrate_stale_global_ccpanes_mcp_config_at(&config_path, None).unwrap()
        );

        let migrated = fs::read_to_string(&config_path).unwrap();
        assert!(migrated.contains("# keep root comment"));
        assert!(migrated.contains("[mcp_servers.fetch]"));
        assert!(!migrated.contains("[mcp_servers.ccpanes]"));
        assert!(!migrated.contains("CC_PANES_API_TOKEN"));

        let backup_path = CodexAdapter::sibling_path_with_suffix(&config_path, ".bak");
        let backup = fs::read_to_string(backup_path).unwrap();
        assert!(backup.contains("[mcp_servers.ccpanes]"));
        assert!(backup.contains("CC_PANES_API_TOKEN"));
    }

    /// 迁移以前会用 `fs::copy` 覆盖用户自己的 `config.toml.bak`。
    #[test]
    fn stale_migration_keeps_an_existing_user_backup() {
        let dir = tempdir().unwrap();
        let data = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        let backup_path = dir.path().join("config.toml.bak");
        fs::write(
            &config_path,
            "[mcp_servers.ccpanes]\nbearer_token_env_var = \"CC_PANES_API_TOKEN\"\n",
        )
        .unwrap();
        fs::write(&backup_path, "# mine\n").unwrap();

        assert!(CodexAdapter::migrate_stale_global_ccpanes_mcp_config_at(
            &config_path,
            Some(data.path())
        )
        .unwrap());

        assert!(!fs::read_to_string(&config_path)
            .unwrap()
            .contains("ccpanes"));
        assert_eq!(fs::read_to_string(&backup_path).unwrap(), "# mine\n");
        assert!(!crate::config_backup::remove_own_backup(data.path(), &backup_path).unwrap());
    }

    #[test]
    fn non_matching_global_ccpanes_config_is_preserved() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        fs::write(
            &config_path,
            r#"[mcp_servers.ccpanes]
url = "https://example.com/mcp"
bearer_token_env_var = "USER_TOKEN"
"#,
        )
        .unwrap();

        assert!(
            !CodexAdapter::migrate_stale_global_ccpanes_mcp_config_at(&config_path, None).unwrap()
        );

        let migrated = fs::read_to_string(&config_path).unwrap();
        assert!(migrated.contains("[mcp_servers.ccpanes]"));
        assert!(migrated.contains("USER_TOKEN"));
        assert!(!CodexAdapter::sibling_path_with_suffix(&config_path, ".bak").exists());
    }

    #[test]
    fn developer_instructions_override_uses_codex_cli_config() {
        let mut args = Vec::new();

        CodexAdapter::push_developer_instructions_override(
            &mut args,
            "CC-Panes launch profile skill",
        );

        assert_eq!(
            args,
            vec![
                "-c",
                "developer_instructions=\"CC-Panes launch profile skill\""
            ]
        );
    }

    #[test]
    fn build_command_injects_reasoning_effort_before_resume() {
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
        ctx.adapter_options
            .insert("effort".to_string(), serde_json::json!("high"));

        let result = adapter.build_command(&ctx).unwrap();

        let effort_pos = result
            .args
            .iter()
            .position(|arg| arg == "model_reasoning_effort=high")
            .expect("effort override present");
        assert_eq!(result.args[effort_pos - 1], "-c");
        let resume_pos = result
            .args
            .iter()
            .position(|arg| arg == "resume")
            .expect("resume subcommand present");
        assert!(effort_pos < resume_pos, "-c must precede resume subcommand");
    }

    fn screen_mode_args(screen_mode: Option<&str>) -> Vec<String> {
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
        if let Some(mode) = screen_mode {
            ctx.adapter_options
                .insert("screenMode".to_string(), serde_json::json!(mode));
        }
        adapter.build_command(&ctx).unwrap().args
    }

    #[test]
    fn build_command_injects_fullscreen_screen_mode_before_resume_by_default() {
        let args = screen_mode_args(None);

        let mode_pos = args
            .iter()
            .position(|arg| arg == "tui.fullscreen_transcript=true")
            .expect("screen mode override present");
        assert_eq!(args[mode_pos - 1], "-c");
        let resume_pos = args
            .iter()
            .position(|arg| arg == "resume")
            .expect("resume subcommand present");
        assert!(mode_pos < resume_pos, "-c must precede resume subcommand");
    }

    fn perf_args(lightweight: Option<bool>, low_spec: Option<bool>) -> Vec<String> {
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
        if let Some(value) = lightweight {
            ctx.adapter_options.insert(
                crate::CODEX_LIGHTWEIGHT_OPTION.to_string(),
                serde_json::json!(value),
            );
        }
        if let Some(value) = low_spec {
            ctx.adapter_options.insert(
                crate::CODEX_LOW_SPEC_OPTION.to_string(),
                serde_json::json!(value),
            );
        }
        adapter.build_command(&ctx).unwrap().args
    }

    #[test]
    fn build_command_lightweight_option_disables_animations_and_auto_recap_before_resume() {
        let args = perf_args(Some(true), None);

        let anim_pos = args
            .iter()
            .position(|arg| arg == "tui.animations=false")
            .expect("animations override present");
        assert_eq!(args[anim_pos - 1], "-c");
        let recap_pos = args
            .iter()
            .position(|arg| arg == "tui.auto_recap=false")
            .expect("auto_recap override present");
        assert_eq!(args[recap_pos - 1], "-c");
        let resume_pos = args.iter().position(|arg| arg == "resume").unwrap();
        assert!(anim_pos < resume_pos && recap_pos < resume_pos);
        assert!(!args
            .iter()
            .any(|arg| arg.starts_with("agents.max_concurrent_threads_per_session")));
    }

    #[test]
    fn build_command_low_spec_option_caps_agent_threads() {
        let args = perf_args(None, Some(true));

        assert!(args
            .iter()
            .any(|arg| arg == "agents.max_concurrent_threads_per_session=2"));
        assert!(!args.iter().any(|arg| arg.starts_with("tui.animations")));
    }

    #[test]
    fn build_command_without_perf_options_or_with_false_injects_nothing() {
        for args in [perf_args(None, None), perf_args(Some(false), Some(false))] {
            assert!(!args.iter().any(|arg| arg.starts_with("tui.animations")));
            assert!(!args.iter().any(|arg| arg.starts_with("tui.auto_recap")));
            assert!(!args
                .iter()
                .any(|arg| arg.starts_with("agents.max_concurrent_threads_per_session")));
        }
    }

    /// 决策回归：并行度环境靠 Codex 默认 `inherit="all"` 进 shell 工具，绝不用
    /// `-c shell_environment_policy.set.*` 再写一遍（见 push_tui_perf_overrides 文档）。
    #[test]
    fn build_command_never_emits_shell_environment_policy_overrides() {
        for args in [perf_args(None, None), perf_args(Some(true), Some(true))] {
            assert!(
                !args
                    .iter()
                    .any(|arg| arg.contains("shell_environment_policy")),
                "unexpected shell_environment_policy override in {args:?}"
            );
        }
    }

    #[test]
    fn build_command_screen_mode_option_variants() {
        // (screenMode 选项, 期望注入的 override；None = 不注入)
        let cases = [
            // 显式选项覆盖默认
            ("scrollback", Some("tui.fullscreen_transcript=false")),
            // inherit 跳过注入
            ("inherit", None),
            // 非法值回落 fullscreen
            ("bogus", Some("tui.fullscreen_transcript=true")),
        ];
        for (mode, expected) in cases {
            let args = screen_mode_args(Some(mode));
            match expected {
                Some(arg) => assert!(args.iter().any(|a| a == arg), "{mode}: {args:?}"),
                None => assert!(
                    !args
                        .iter()
                        .any(|a| a.starts_with("tui.fullscreen_transcript")),
                    "{mode}: {args:?}"
                ),
            }
        }
    }

    #[test]
    fn build_command_maps_max_effort_to_xhigh() {
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
        ctx.adapter_options
            .insert("effort".to_string(), serde_json::json!("max"));

        let result = adapter.build_command(&ctx).unwrap();

        assert!(result
            .args
            .iter()
            .any(|arg| arg == "model_reasoning_effort=xhigh"));
        assert!(!result
            .args
            .iter()
            .any(|arg| arg.contains("model_reasoning_effort=max")));
    }

    #[test]
    fn build_command_places_extra_args_before_resume_subcommand() {
        let adapter = CodexAdapter::new();
        let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
        ctx.adapter_options
            .insert("extraArgs".to_string(), serde_json::json!(["--foo", "bar"]));

        let result = adapter.build_command(&ctx).unwrap();

        let foo_pos = result
            .args
            .iter()
            .position(|arg| arg == "--foo")
            .expect("extra arg present");
        assert_eq!(result.args[foo_pos + 1], "bar");
        let resume_pos = result
            .args
            .iter()
            .position(|arg| arg == "resume")
            .expect("resume subcommand present");
        assert!(foo_pos < resume_pos, "extraArgs must precede resume");
        assert_eq!(result.args.last().map(String::as_str), Some("hello"));
    }

    #[test]
    fn yolo_mode_arg_uses_codex_bypass_flag() {
        let mut args = Vec::new();

        CodexAdapter::push_yolo_mode_arg(&mut args);

        assert_eq!(
            args,
            vec!["--dangerously-bypass-approvals-and-sandbox".to_string()]
        );
    }

    #[test]
    fn copy_sessions_tree_migrates_by_relative_path_and_skips_existing() {
        let legacy = tempdir().unwrap();
        let real = tempdir().unwrap();

        // 旧隔离目录的 sessions 子树：sessions/2026/05/30/rollout-a.jsonl
        let leg_day = legacy.path().join("2026").join("05").join("30");
        fs::create_dir_all(&leg_day).unwrap();
        fs::write(leg_day.join("rollout-a.jsonl"), "legacy-a").unwrap();
        fs::write(leg_day.join("rollout-b.jsonl"), "legacy-b").unwrap();

        // 真实 home 已存在同相对路径的 rollout-b（内容不同），迁移须跳过、不覆盖
        let real_day = real.path().join("2026").join("05").join("30");
        fs::create_dir_all(&real_day).unwrap();
        fs::write(real_day.join("rollout-b.jsonl"), "REAL-b").unwrap();

        CodexAdapter::copy_sessions_tree(legacy.path(), real.path());

        // 新文件按原相对路径补齐
        assert_eq!(
            fs::read_to_string(real_day.join("rollout-a.jsonl")).unwrap(),
            "legacy-a"
        );
        // 已存在的不被覆盖
        assert_eq!(
            fs::read_to_string(real_day.join("rollout-b.jsonl")).unwrap(),
            "REAL-b"
        );
    }

    #[test]
    fn mcp_isolation_disables_configured_servers_outside_allowlist() {
        let mut args = Vec::new();
        let configured = BTreeSet::from([
            "ccpanes".to_string(),
            "fetch".to_string(),
            "chrome-devtools-windows".to_string(),
            "Desktop Commander".to_string(),
        ]);

        CodexAdapter::push_mcp_isolation_overrides_for_names(
            &mut args,
            &["ccpanes".to_string(), "fetch".to_string()],
            configured,
        );

        assert_eq!(
            args,
            vec![
                "-c",
                "mcp_servers.\"Desktop Commander\".enabled=false",
                "-c",
                "mcp_servers.chrome-devtools-windows.enabled=false",
            ]
        );
    }

    // ============ cc-pane 抽象事件映射测试 ============

    #[test]
    fn map_cc_pane_event_covers_only_verified_events() {
        let a = CodexAdapter::new();
        // 支持的事件
        assert!(a.map_cc_pane_event(&CcPaneEvent::SessionInit).is_some());
        assert!(a.map_cc_pane_event(&CcPaneEvent::SessionResume).is_some());
        assert!(a
            .map_cc_pane_event(&CcPaneEvent::ToolAfter(ToolMatcher::any()))
            .is_some());
        assert!(a.map_cc_pane_event(&CcPaneEvent::PromptBefore).is_some());
        assert!(a.map_cc_pane_event(&CcPaneEvent::TurnEnd).is_some());

        // 不支持的事件应返回 None
        assert!(a.map_cc_pane_event(&CcPaneEvent::SessionEnd).is_none());
        assert!(a
            .map_cc_pane_event(&CcPaneEvent::ToolBefore(ToolMatcher::any()))
            .is_none());
        assert!(a.map_cc_pane_event(&CcPaneEvent::BeforeCompact).is_none());
        assert!(a.map_cc_pane_event(&CcPaneEvent::WaitingInput).is_none());
        assert!(a.map_cc_pane_event(&CcPaneEvent::Error).is_none());
    }

    #[test]
    fn unsupported_cc_pane_event_reason_nonempty_for_unsupported() {
        let a = CodexAdapter::new();
        // 支持的事件 reason 应为 None
        assert!(a
            .unsupported_cc_pane_event_reason(&CcPaneEvent::SessionInit)
            .is_none());
        // 不支持的事件 reason 应非空
        let reason = a.unsupported_cc_pane_event_reason(&CcPaneEvent::SessionEnd);
        assert!(reason.is_some() && !reason.unwrap().is_empty());
    }

    #[test]
    fn build_command_creates_native_fork_without_resuming_parent() {
        let mut ctx = test_context(Some("fixture-cli"));
        ctx.resume_id = None;
        ctx.adapter_options
            .insert("forkSessionId".into(), serde_json::json!("parent-id"));
        let result = CodexAdapter::new().build_command(&ctx).unwrap();
        assert!(result.args.windows(2).any(|p| p == ["fork", "parent-id"]));
        assert!(!result.args.iter().any(|p| p == "resume"));
    }

    #[test]
    fn hub_covered_names_only_disable_sections_the_user_config_has() {
        let configured = BTreeSet::from(["fetch".to_string(), "mine".to_string()]);
        let covered = vec!["fetch".to_string(), "chrome".to_string()];
        assert_eq!(
            CodexAdapter::hub_covered_names_to_disable(&covered, &configured),
            vec!["fetch".to_string()]
        );
        assert!(CodexAdapter::hub_covered_names_to_disable(&[], &configured).is_empty());
    }
}
