//! Claude Code CLI 适配器

use crate::descriptor::{
    AcpDescriptor, AcpProgram, CliDescriptor, EndpointPreference, HomeDescriptor,
    InstallDescriptor, InstallMethod, ProviderEnvDescriptor, WslInstall, ANY_OS, GEMINI_API_BASE,
    MAC, SCRIPT, UNIX, WINDOWS,
};
use crate::launch_args::{
    build_launch_args, nonblank, push_flag, push_model, LaunchArgs, LaunchArgsInput, LaunchOption,
};
use crate::{
    build_guarded_hook_command, is_guarded_hook_command, resolve_executable, CcPaneEvent,
    CliAdapterContext, CliCommandResult, CliToolAdapter, CliToolCapabilities, CliToolInfo,
    HookCommandShell, NativeHookBinding, PermissionRequestCapability,
    PermissionRequestValidationError, ProjectHookDefinition, ProjectHookStatus,
    StructuredPermissionRequest, ToolKind, ToolMatcher,
};
use anyhow::{anyhow, Context, Result};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::{info, warn};

const HOOK_BINARY_NAME: &str = "cc-panes-cli-hook";
const LEGACY_HOOK_BINARY_NAME: &str = "cc-panes-hook";
const LEGACY_PYTHON_FILES: &[&str] = &["ccpanes-inject.py", "ccpanes-plan-archive.py"];
const PROVIDER_SETTINGS_PREFIX: &str = "claude-provider-";
const PROVIDER_ENV_RESET_KEYS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "AWS_REGION",
    "AWS_PROFILE",
    "CLOUD_ML_REGION",
    "ANTHROPIC_VERTEX_PROJECT_ID",
];
const MODEL_ENV_KEYS: &[&str] = &[
    "ANTHROPIC_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "CLAUDE_CODE_SUBAGENT_MODEL",
];

struct HookDef {
    name: &'static str,
    subcommand: &'static str,
    event: &'static str,
    matcher: &'static str,
    timeout: u32,
    label: &'static str,
}

const HOOK_DEFS: &[HookDef] = &[
    // 阶段 2.5：subcommand 改用 cc-pane 事件名。
    // 旧二进制（不识别 cc-pane 事件子命令）会因 clap 报错而 exit 1，
    // 但 hook 配置里的 timeout 兜底；新二进制走 dispatch_with_business
    // → 上报状态机 + 调旧业务逻辑（context 注入 / plan 归档）。
    HookDef {
        name: "session-inject",
        subcommand: "session-init",
        event: "SessionStart",
        matcher: "startup",
        timeout: 10,
        label: "Context Inject (Init)",
    },
    HookDef {
        name: "session-resume-inject",
        subcommand: "session-resume",
        event: "SessionStart",
        matcher: "resume|compact|clear",
        timeout: 10,
        label: "Context Inject (Resume)",
    },
    HookDef {
        name: "plan-archive",
        subcommand: "tool-after",
        event: "PostToolUse",
        matcher: "",
        timeout: 5,
        label: "Plan Archive",
    },
    // ============ 阶段 2 状态机驱动 hook ============
    HookDef {
        name: "state-prompt-before",
        subcommand: "prompt-before",
        event: "UserPromptSubmit",
        matcher: "",
        timeout: 10,
        label: "State: prompt before",
    },
    HookDef {
        name: "state-tool-before",
        subcommand: "tool-before",
        event: "PreToolUse",
        matcher: "",
        timeout: 60,
        label: "State: tool before",
    },
    HookDef {
        name: "state-turn-end",
        subcommand: "turn-end",
        event: "Stop",
        matcher: "",
        timeout: 10,
        label: "State: turn end",
    },
    HookDef {
        name: "state-before-compact",
        subcommand: "before-compact",
        event: "PreCompact",
        matcher: "manual|auto",
        timeout: 15,
        label: "State: before compact",
    },
    HookDef {
        name: "state-waiting-input",
        subcommand: "waiting-input",
        event: "Notification",
        // 只收「agent 真的被挡住、在等人拍板」的两类。三类历史误收已移除：
        //   idle_prompt          —— 输入框闲置 60s 才发，是「人走开了」不是「agent 卡住了」；
        //                           turn_end 已经通知过一次，这条纯属第二次打扰。
        //   elicitation_complete —— 对话框**结束**事件，语义与 WaitingInput 相反；
        //   elicitation_response —— 用户**已回答**事件，同上。
        // 后两类会在人答完之后把会话重新标成 WaitingInput（状态卡住 + 再弹一条），
        // 一次问答因此至少产出两条通知。清除靠后续正常事件（tool-before/turn-end）自然推进。
        matcher: "permission_prompt|elicitation_dialog",
        timeout: 5,
        label: "State: waiting input",
    },
    HookDef {
        name: "state-error",
        subcommand: "error",
        event: "StopFailure",
        matcher: "",
        timeout: 5,
        label: "State: error",
    },
    HookDef {
        name: "state-session-end",
        subcommand: "session-end",
        event: "SessionEnd",
        matcher: "",
        timeout: 5,
        label: "State: session end",
    },
    HookDef {
        name: "task-queue-permission-request",
        subcommand: "permission-request",
        event: "PermissionRequest",
        matcher: "",
        // 普通请求 750ms 内返回；交给 leader 审时最多等 2 分钟（docs/120），这里留余量。
        timeout: 135,
        label: "Task queue: permission request",
    },
];

/// Claude 的 ACP 桥（`npx -y` 的包与 pin 版本）。
pub const CLAUDE_ACP_PACKAGE: &str = "@agentclientprotocol/claude-agent-acp@0.70.0";

/// 静态知识（docs/124 descriptor 组）。
pub(crate) const DESCRIPTOR: CliDescriptor = CliDescriptor {
    id: "claude",
    display_name: "Claude Code",
    product_name: "Claude Code",
    short_name: "Claude",
    executable: "claude",
    always_auto_approves: false,
    // `CLAUDE_CONFIG_DIR` 替换 `~/.claude`。换目录后全局状态文件是 `<目录>/.claude.json`
    // （里面有账号邮箱，也有用户级 MCP——它不共享）。
    home: Some(HomeDescriptor {
        dir_env_var: "CLAUDE_CONFIG_DIR",
        default_rel_home: ".claude",
        data_subdir: None,
        transcript_subdir: Some("projects"),
        shared: &[
            "settings.json",
            "keybindings.json",
            "CLAUDE.md",
            "skills",
            "commands",
            "agents",
            "rules",
            "output-styles",
            "hooks",
            "plugins",
            // 计划文件：不是凭据也不是会话历史，共享后各账号写的 plan 都落在默认目录一处
            // （`settings.json` 里的 `plansDirectory` 本就是共享的）。账号里已有非空 plans 目录时保持不动。
            "plans",
        ],
        isolated: &[
            ".claude.json",
            ".credentials.json",
            "projects",
            "history.jsonl",
            "sessions",
            "todos",
            "shell-snapshots",
            "session-env",
            "file-history",
        ],
        isolation_env: None,
    }),
    install: InstallDescriptor {
        homepage: Some("https://code.claude.com/docs/en/setup"),
        methods: &[
            InstallMethod::new(
                SCRIPT,
                "curl -fsSL https://claude.ai/install.sh | bash",
                UNIX,
                Some("curl"),
            ),
            InstallMethod::new(
                SCRIPT,
                "irm https://claude.ai/install.ps1 | iex",
                WINDOWS,
                None,
            ),
            InstallMethod::new(
                "Homebrew",
                "brew install --cask claude-code",
                MAC,
                Some("brew"),
            ),
            InstallMethod::new(
                "npm",
                "npm install -g @anthropic-ai/claude-code",
                ANY_OS,
                Some("npm"),
            ),
        ],
        npm_package: Some("@anthropic-ai/claude-code"),
        pypi_package: None,
        self_update: Some("claude update"),
        wsl: Some(WslInstall::Npm),
        missing_hint: None,
    },
    provider_env: ProviderEnvDescriptor {
        conflict_vars: &[
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_MODEL",
            "ANTHROPIC_DEFAULT_SONNET_MODEL",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            "ANTHROPIC_DEFAULT_OPUS_MODEL",
            "CLAUDE_CODE_SUBAGENT_MODEL",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "AWS_REGION",
            "AWS_PROFILE",
            "CLOUD_ML_REGION",
            "ANTHROPIC_VERTEX_PROJECT_ID",
            "CLAUDE_CONFIG_DIR",
        ],
        telemetry_opt_out: &[("DISABLE_TELEMETRY", "1"), ("DISABLE_ERROR_REPORTING", "1")],
        endpoint: EndpointPreference::Anthropic,
        gemini_base_url_var: GEMINI_API_BASE,
    },
    acp: Some(AcpDescriptor {
        label: "Claude Code",
        program: AcpProgram::Npx(CLAUDE_ACP_PACKAGE),
        args: &[],
        requirement: "npm (npx) + logged-in Claude Code",
        env: &[],
        registry_id: Some("claude-acp"),
    }),
};

pub struct ClaudeAdapter {
    info: CliToolInfo,
    caps: CliToolCapabilities,
}

fn validated_permission_string(payload: &serde_json::Value, key: &str) -> Option<String> {
    let value = payload.get(key)?.as_str()?;
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed != value {
        return None;
    }
    Some(value.to_string())
}

impl ClaudeAdapter {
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
                supports_issued_session_id: true,
                supports_rpc: false,
                supports_structured_result: false,
                supports_yolo: true,
                supports_orchestrated_launch: true,
                // effort 经 MAX_THINKING_TOKENS env 注入；verbose/maxTurns 有原生 flag
                supports_effort_option: true,
                supports_verbose_option: true,
                supports_max_turns_option: true,
                compatible_provider_types: vec![
                    "anthropic".into(),
                    "bedrock".into(),
                    "vertex".into(),
                    "proxy".into(),
                    "config_profile".into(),
                ],
            },
        }
    }

    fn push_yolo_mode_arg(args: &mut Vec<String>) {
        args.push("--dangerously-skip-permissions".to_string());
    }

    fn cleanup_stale_provider_settings(data_dir: &Path, current_file: &str) {
        let Ok(entries) = fs::read_dir(data_dir) else {
            return;
        };
        let cutoff = std::time::SystemTime::now() - Duration::from_secs(3600);
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(PROVIDER_SETTINGS_PREFIX)
                && name.ends_with(".json")
                && name != current_file
                && entry
                    .metadata()
                    .and_then(|metadata| metadata.modified())
                    .is_ok_and(|modified| modified < cutoff)
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    fn generate_provider_settings(ctx: &CliAdapterContext) -> Result<Option<String>> {
        // 分层原生配置（中转站片段 ← 运行配置片段，core 已深合并）：作为 settings 打底，
        // 生成的 env 在路由键上胜出。
        let mut settings = ctx
            .adapter_options
            .get(crate::NATIVE_CLAUDE_SETTINGS_OPTION)
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        let env = Self::managed_provider_env(ctx)?;
        if env.is_none() && settings.is_empty() {
            return Ok(None);
        }
        if let Some(env) = env {
            let mut merged_env = match settings.remove("env") {
                Some(serde_json::Value::Object(map)) => map,
                _ => serde_json::Map::new(),
            };
            for (key, value) in env {
                merged_env.insert(key, serde_json::Value::String(value));
            }
            settings.insert("env".to_string(), serde_json::Value::Object(merged_env));
        }

        let file_name = format!("{PROVIDER_SETTINGS_PREFIX}{}.json", ctx.session_id);
        let settings_path = ctx.data_dir.join(&file_name);
        Self::cleanup_stale_provider_settings(&ctx.data_dir, &file_name);
        let content = serde_json::to_vec(&serde_json::Value::Object(settings))?;
        crate::atomic_file::write_atomic(&settings_path, content)?;
        Ok(Some(settings_path.to_string_lossy().into_owned()))
    }

    /// 托管供应商要写进 `--settings` 的 env；非托管返回 `None`。
    fn managed_provider_env(ctx: &CliAdapterContext) -> Result<Option<HashMap<String, String>>> {
        let Some(value) = ctx.adapter_options.get(crate::MANAGED_PROVIDER_ENV_OPTION) else {
            return Ok(None);
        };
        let mut env: HashMap<String, String> = serde_json::from_value(value.clone())
            .context("managed Claude Provider environment is invalid")?;
        if env.is_empty() {
            return Ok(None);
        }

        // Claude loads user settings after process creation. Explicitly reset all routing keys,
        // then apply the selected Provider and model through command-line settings precedence.
        for key in PROVIDER_ENV_RESET_KEYS {
            env.entry((*key).to_string()).or_default();
        }
        let model = ctx.model_id().unwrap_or_default().to_string();
        // 如果 Provider 模型有 `contextSize`（如 `"1m"` / `"500k"`），按 ccpanel 规则
        // 给 ANTHROPIC_MODEL 拼 `[<size>]` 后缀——Claude Code 看到后缀才会用真实窗口
        // 而非 200k 默认；空 / `"200k"`（默认）/ `"custom"` 不拼（与 ccpanel
        // `apply_context_size_suffix` 同源）。其他 CLI（codex/opencode/...）不解析
        // 后缀，故只在 claude 注入。
        let model = match (ctx.context_size(), model.is_empty()) {
            (Some(cs), false) => crate::context_size::apply_context_size_suffix(&model, &cs),
            _ => model,
        };
        for key in MODEL_ENV_KEYS {
            env.insert((*key).to_string(), model.clone());
        }
        // 用户在供应商 / 账号上填的环境变量优先于自动生成的值，包括上面强制写入的模型键
        // （例如中转站要求的 `ANTHROPIC_DEFAULT_HAIKU_MODEL`）。
        if let Some(custom) = ctx
            .adapter_options
            .get(crate::MANAGED_PROVIDER_CUSTOM_ENV_OPTION)
        {
            let custom: HashMap<String, String> = serde_json::from_value(custom.clone())
                .context("managed Claude Provider custom environment is invalid")?;
            env.extend(custom);
        }
        Ok(Some(env))
    }

    /// 生成 MCP 配置文件，返回路径
    /// 配置 CC-Panes 的 HTTP/stdio MCP 端点 + 用户全局 MCP 服务器
    fn generate_mcp_config(&self, ctx: &CliAdapterContext) -> Option<String> {
        // 启动档关掉 ccpanes 时只写共享 + 工作空间层（docs/110 批 0），不再要求
        // orchestrator 在线。
        let wants_ccpanes = ctx.wants_ccpanes_mcp();
        let proxy = wants_ccpanes
            .then(|| crate::mcp_proxy_invocation(ctx))
            .flatten();
        let http_endpoint = if wants_ccpanes && proxy.is_none() {
            Some((ctx.orchestrator_port?, ctx.orchestrator_token.as_ref()?))
        } else {
            None
        };

        info!(
            "[claude] generate_mcp_config: mode={}, shared_mcp={} servers, session={}",
            if proxy.is_some() {
                "stdio-proxy"
            } else {
                "http"
            },
            ctx.shared_mcp_urls.len(),
            ctx.session_id
        );

        // NOTE: 不做 TCP 健康检查。generate_mcp_config 在 Orchestrator 进程内部调用
        // （create_session → build_command），此时 Orchestrator 必然在运行。
        // 之前的 200ms connect_timeout 在高并发启动时会误判失败，导致 --mcp-config
        // 不被添加到 args，使 Claude CLI 将后续 prompt 位置参数误解为 flag 值。

        // Per-session MCP 配置文件，避免并发写同一文件的竞态
        let file_name = format!("mcp-{}.json", ctx.session_id);
        let config_path = ctx.data_dir.join(&file_name);

        crate::mcp_config_lifecycle::collect_retired_configs(&ctx.data_dir, &file_name);

        let ccpanes_server = if !wants_ccpanes {
            None
        } else if let Some(proxy) = proxy {
            Some(serde_json::json!({
                "type": "stdio",
                "command": proxy.command,
                "args": proxy.args,
            }))
        } else {
            let (port, token) = http_endpoint?;
            // HTTP 灰度关闭路径保持原行为。launchId 继续传给 orchestrator，
            // token 同时走 header 与 query 以兼容旧 Claude Code。
            let mut mcp_url = format!("http://127.0.0.1:{}/mcp?token={}", port, token);
            if let Some(launch_id) = ctx.launch_id.as_deref() {
                mcp_url.push_str("&launchId=");
                mcp_url.push_str(launch_id);
            }
            Some(serde_json::json!({
                "type": "http",
                "url": mcp_url,
                "headers": {
                    "Authorization": format!("Bearer {}", token)
                }
            }))
        };

        let mut mcp_servers = serde_json::Map::new();
        if !cfg!(test) {
            Self::cleanup_legacy_global_mcp_servers(ctx);
        }

        // 合并用户全局 MCP 配置（低优先级）
        // 跳过已在 shared_mcp_urls 中的 server（它们将以 HTTP 模式注入）。
        // 隔离（docs/110 批 3）：只合并启动档显式允许的名字——会话带 `--strict-mcp-config`，
        // 不在这份文件里的 server 一律不加载，所以这里就是用户 server 的唯一入口。
        if let Some(serde_json::Value::Object(user_servers)) = if cfg!(test) {
            None
        } else {
            Self::read_user_global_mcp_servers(ctx)
        } {
            let total = user_servers.len();
            let mut merged = 0;
            let mut skipped = 0;
            for (name, config) in user_servers {
                if Self::should_skip_user_global_mcp_server(&name, &config) {
                    skipped += 1;
                    info!("[claude] Skipping legacy or managed MCP '{}'", name);
                } else if ctx.shared_mcp_urls.contains_key(&name) {
                    skipped += 1;
                    info!("[claude] Skipping stdio '{}' (shared HTTP available)", name);
                } else if ctx.hub_covered_mcp_servers.contains(&name) {
                    skipped += 1;
                    info!("[claude] Skipping '{}' (served through ccpanes-hub)", name);
                } else if !Self::user_server_allowed(ctx, &name) {
                    skipped += 1;
                    info!(
                        "[claude] Skipping '{}' (not selected by the isolating launch profile)",
                        name
                    );
                } else {
                    mcp_servers.insert(name, config);
                    merged += 1;
                }
            }
            info!(
                "[claude] User global MCP: {} total, {} merged, {} skipped (shared)",
                total, merged, skipped
            );
        }

        // 工作空间层 + 项目覆盖层（docs/98）：覆盖用户全局同名，低于 shared / ccpanes
        let mut workspace_injected = 0usize;
        for (name, config) in ctx.allowed_workspace_mcp_servers() {
            // hub 覆盖的同名服务器以 hub 为准（与「共享版覆盖工作空间同名」同口径）
            if name == "ccpanes" || ctx.hub_covered_mcp_servers.contains(name) {
                continue;
            }
            mcp_servers.insert(name.clone(), config.clone());
            workspace_injected += 1;
        }
        if workspace_injected > 0 {
            info!(
                "[claude] Injected {} workspace/project MCP servers",
                workspace_injected
            );
        }

        // 注入共享 MCP Server（HTTP 模式）
        for (name, url) in &ctx.shared_mcp_urls {
            if let Some(remote) = ctx.shared_mcp_remote.get(name) {
                let mut entry = serde_json::json!({ "type": remote.transport, "url": url });
                if !remote.headers.is_empty() {
                    entry["headers"] = serde_json::json!(remote.headers);
                }
                mcp_servers.insert(name.clone(), entry);
                continue;
            }
            let shared_server = serde_json::json!({
                "type": "http",
                "url": url
            });
            mcp_servers.insert(name.clone(), shared_server);
        }
        if !ctx.shared_mcp_urls.is_empty() {
            info!(
                "[claude] Injected {} shared MCP servers (HTTP)",
                ctx.shared_mcp_urls.len()
            );
        }

        // ccpanes 服务器（最高优先级，覆盖同名）
        if let Some(ccpanes_server) = ccpanes_server {
            mcp_servers.insert("ccpanes".to_string(), ccpanes_server);
        } else if mcp_servers.is_empty() {
            return None;
        }

        let config = serde_json::json!({ "mcpServers": mcp_servers });

        if let Err(error) = crate::mcp_config_lifecycle::prepare_config(&config_path) {
            tracing::error!(%error, "Failed to prepare Claude MCP config");
            return None;
        }
        match std::fs::write(
            &config_path,
            serde_json::to_string_pretty(&config).unwrap_or_default(),
        ) {
            Ok(_) => {
                info!(
                    "[claude] MCP config written to {} ({} servers)",
                    config_path.display(),
                    mcp_servers.len()
                );
                Some(config_path.to_string_lossy().into_owned())
            }
            Err(e) => {
                tracing::error!("[claude] Failed to write MCP config: {}", e);
                None
            }
        }
    }

    /// 隔离时只放行启动档允许的用户 server；不隔离时全部放行。
    fn user_server_allowed(ctx: &CliAdapterContext, name: &str) -> bool {
        !ctx.disable_unlisted_mcp_servers || ctx.allowed_mcp_server_ids.iter().any(|id| id == name)
    }

    /// 读取这次会话的全局状态文件里的 mcpServers
    fn read_user_global_mcp_servers(ctx: &CliAdapterContext) -> Option<serde_json::Value> {
        let path = Self::global_claude_config_path(ctx)?;
        Self::read_user_global_mcp_servers_at(&path)
    }

    /// Claude Code 的全局状态文件：默认是 `~/.claude.json`；会话用了登录账号
    /// （`CLAUDE_CONFIG_DIR` 指向账号目录）时，Claude 读写的是 `<账号目录>/.claude.json`。
    fn global_claude_config_path(ctx: &CliAdapterContext) -> Option<PathBuf> {
        Self::global_claude_config_path_for(ctx.login_account_dir(), dirs::home_dir())
    }

    fn global_claude_config_path_for(
        account_dir: Option<PathBuf>,
        home: Option<PathBuf>,
    ) -> Option<PathBuf> {
        account_dir.or(home).map(|dir| dir.join(".claude.json"))
    }

    fn read_user_global_mcp_servers_at(path: &Path) -> Option<serde_json::Value> {
        let content = std::fs::read_to_string(path).ok()?;
        let parsed: serde_json::Value = serde_json::from_str(&content).ok()?;
        parsed.get("mcpServers").cloned()
    }

    fn cleanup_legacy_global_mcp_servers(ctx: &CliAdapterContext) {
        let Some(path) = Self::global_claude_config_path(ctx) else {
            return;
        };
        match Self::cleanup_legacy_global_mcp_servers_at(&path) {
            Ok(true) => info!(
                config = %path.display(),
                "claude: removed legacy global ccpanes MCP entries"
            ),
            Ok(false) => {}
            Err(error) => warn!(
                config = %path.display(),
                error = %error,
                "claude: failed to clean legacy global ccpanes MCP entries"
            ),
        }
    }

    fn cleanup_legacy_global_mcp_servers_at(path: &Path) -> Result<bool> {
        if !path.exists() {
            return Ok(false);
        }
        let content = fs::read_to_string(path)?;
        let mut parsed: serde_json::Value = serde_json::from_str(&content)?;
        let Some(servers) = parsed
            .get_mut("mcpServers")
            .and_then(|value| value.as_object_mut())
        else {
            return Ok(false);
        };
        let original_len = servers.len();
        servers.retain(|name, config| !Self::is_legacy_global_ccpanes_mcp_server(name, config));
        if servers.len() == original_len {
            return Ok(false);
        }
        // ~/.claude.json 存有 Claude Code 全部全局状态（项目列表 / oauth / 历史）。
        // 改写前先备份，再走 temp+fsync+rename 原子写，杜绝崩溃/断电截断丢数据。
        let backup_path = {
            let mut name = path
                .file_name()
                .map(|name| name.to_os_string())
                .unwrap_or_else(|| std::ffi::OsString::from(".claude.json"));
            name.push(".ccpanes.bak");
            path.with_file_name(name)
        };
        fs::copy(path, &backup_path).with_context(|| {
            format!(
                "failed to back up Claude config to {}",
                backup_path.display()
            )
        })?;
        crate::fs_atomic::write_atomic(path, serde_json::to_string_pretty(&parsed)?)?;
        Ok(true)
    }

    fn should_skip_user_global_mcp_server(name: &str, config: &serde_json::Value) -> bool {
        name == "ccpanes" || Self::is_legacy_global_ccpanes_mcp_server(name, config)
    }

    fn is_legacy_global_ccpanes_mcp_server(name: &str, config: &serde_json::Value) -> bool {
        name == "ccpanes-fixed" || Self::mcp_command_references_ccpanes_proxy(config)
    }

    fn mcp_command_references_ccpanes_proxy(config: &serde_json::Value) -> bool {
        config
            .get("command")
            .and_then(|command| command.as_str())
            .map(|command| command.contains("ccpanes-proxy"))
            .unwrap_or(false)
    }

    fn get_settings_path(project_path: &Path) -> PathBuf {
        project_path.join(".claude").join("settings.local.json")
    }

    fn get_legacy_hooks_dir(project_path: &Path) -> PathBuf {
        project_path.join(".claude").join("hooks")
    }

    fn read_settings(settings_path: &Path) -> Result<serde_json::Value> {
        if settings_path.exists() {
            let content = fs::read_to_string(settings_path)?;
            // 解析失败必须中止 sync，绝不能回退空对象——那会在随后的 write 里
            // 把用户整份 settings.local.json（含 permissions）静默清空。
            // 宁可这次 hook 缺席，也不能吞掉用户配置。
            serde_json::from_str(&content).with_context(|| {
                format!(
                    "failed to parse {} (refusing to overwrite user settings)",
                    settings_path.display()
                )
            })
        } else {
            Ok(serde_json::json!({}))
        }
    }

    fn write_settings(settings_path: &Path, settings: &serde_json::Value) -> Result<()> {
        if let Some(parent) = settings_path.parent() {
            fs::create_dir_all(parent)?;
        }
        // 原子写：settings.local.json 是 read-modify-write 的用户文件，
        // 裸 fs::write 在并发/中断下会留半截 JSON（对齐用户全局路径的纪律）
        crate::fs_atomic::write_atomic(settings_path, serde_json::to_string_pretty(settings)?)?;
        Ok(())
    }

    fn cleanup_legacy_python_scripts(project_path: &Path) {
        let hooks_dir = Self::get_legacy_hooks_dir(project_path);
        for file in LEGACY_PYTHON_FILES {
            let path = hooks_dir.join(file);
            if path.exists() {
                let _ = fs::remove_file(path);
            }
        }
    }

    fn build_hook_command(binary_path: &Path, def: &HookDef) -> String {
        let shell = if cfg!(windows) {
            HookCommandShell::Windows
        } else {
            HookCommandShell::Posix
        };
        build_guarded_hook_command(binary_path, def.subcommand, shell)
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

    fn merge_ccpanes_hook_entry(
        hooks_obj: &mut serde_json::Map<String, serde_json::Value>,
        def: &HookDef,
        entry: serde_json::Value,
    ) {
        // 提取本次 entry 的 (matcher, subcommand) 作为去重 key。
        // 同一 event 下允许多个 ccpanes hook 共存（matcher 或 subcommand 不同）；
        // 仅当 matcher 与 subcommand 都匹配时才视为重复，覆盖之。
        if let Some(entries) = hooks_obj
            .entry(def.event.to_string())
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
        {
            entries.retain(|existing| !Self::ccpanes_hook_entry_matches_def(existing, def));
            entries.push(entry);
        }
    }

    fn ccpanes_hook_entry_matches_def(entry: &serde_json::Value, def: &HookDef) -> bool {
        if !Self::is_ccpanes_hook_entry(entry) {
            return false;
        }
        let matcher = entry.get("matcher").and_then(|v| v.as_str()).unwrap_or("");
        if matcher != def.matcher && !Self::legacy_matchers_for_def(def).contains(&matcher) {
            return false;
        }
        let command = entry
            .get("hooks")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|h| h.get("command"))
            .and_then(|c| c.as_str())
            .unwrap_or("");
        std::iter::once(def.subcommand)
            .chain(Self::legacy_subcommands_for_def(def).iter().copied())
            .any(|subcommand| command.contains(subcommand))
    }

    fn legacy_subcommands_for_def(def: &HookDef) -> &'static [&'static str] {
        match def.name {
            "session-inject" => &["session-start"],
            "plan-archive" => &["plan-archive"],
            _ => &[],
        }
    }

    fn legacy_matchers_for_def(def: &HookDef) -> &'static [&'static str] {
        match def.name {
            "session-inject" => &["startup|resume"],
            "session-resume-inject" => &["resume|compact"],
            // 旧五类 matcher（含 idle_prompt）：不登记在这里的话，sync 认不出旧
            // 条目是我们的，清不掉也升不了级——旧 entry 带着 idle_prompt 继续
            // 误报「需要你输入」（输入框闲置 ≠ agent 卡住），且 grok 经 Claude
            // 兼容层执行同一份 hooks 时同样中招。
            "state-waiting-input" => {
                &["permission_prompt|elicitation_dialog|elicitation_complete|elicitation_response|idle_prompt"]
            }
            _ => &[],
        }
    }

    fn unregister_ccpanes_hook_entries_for_def(
        hooks_obj: &mut serde_json::Map<String, serde_json::Value>,
        def: &HookDef,
    ) {
        // 仅剔除与该 def 完全对应的 ccpanes hook entry（matcher + subcommand 都匹配）。
        if let Some(entries) = hooks_obj
            .get_mut(def.event)
            .and_then(|value| value.as_array_mut())
        {
            entries.retain(|entry| !Self::ccpanes_hook_entry_matches_def(entry, def));
        }
    }

    #[allow(dead_code)]
    fn unregister_ccpanes_hook_entries(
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

    fn hook_enabled_in_settings(settings: &serde_json::Value, def: &HookDef) -> bool {
        let entries = match settings
            .get("hooks")
            .and_then(|hooks| hooks.get(def.event))
            .and_then(|value| value.as_array())
        {
            Some(entries) => entries,
            None => return false,
        };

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
    }

    fn resolve_claude_path() -> Result<PathBuf> {
        #[cfg(not(windows))]
        {
            resolve_executable("claude")
        }

        #[cfg(windows)]
        {
            if let Ok(path) = resolve_executable("claude") {
                return Ok(path);
            }

            if let Some(path) = Self::find_windows_claude_path() {
                return Ok(path);
            }

            Err(anyhow!("claude CLI not found in PATH"))
        }
    }

    #[cfg(windows)]
    fn find_windows_claude_path() -> Option<PathBuf> {
        let mut dirs = Vec::new();

        if let Some(home) = dirs::home_dir() {
            dirs.push(home.join(".local").join("bin"));
            dirs.push(home.join("AppData").join("Roaming").join("npm"));
            dirs.push(home.join("scoop").join("shims"));
        }

        if let Ok(app_data) = std::env::var("APPDATA") {
            dirs.push(PathBuf::from(app_data).join("npm"));
        }

        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            dirs.push(
                PathBuf::from(local_app_data)
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links"),
            );
        }

        if let Ok(scoop_root) = std::env::var("SCOOP") {
            dirs.push(PathBuf::from(scoop_root).join("shims"));
        }

        if let Ok(path_var) = std::env::var("PATH") {
            dirs.extend(std::env::split_paths(&path_var));
        }

        let extensions = Self::windows_executable_extensions();
        Self::find_executable_in_dirs("claude", &dirs, &extensions)
    }

    #[cfg(any(windows, test))]
    fn find_executable_in_dirs(
        executable: &str,
        dirs: &[PathBuf],
        extensions: &[String],
    ) -> Option<PathBuf> {
        let has_extension = Path::new(executable).extension().is_some();
        let mut seen = Vec::new();

        for dir in dirs {
            if dir.as_os_str().is_empty() || !dir.is_dir() {
                continue;
            }

            let normalized = dir.to_string_lossy().to_ascii_lowercase();
            if seen.iter().any(|value| value == &normalized) {
                continue;
            }
            seen.push(normalized);

            let direct = dir.join(executable);
            if direct.is_file() {
                return Some(direct);
            }

            if has_extension {
                continue;
            }

            for extension in extensions {
                let candidate = dir.join(format!("{}{}", executable, extension));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }

        None
    }

    #[cfg(windows)]
    fn windows_executable_extensions() -> Vec<String> {
        let from_env = std::env::var("PATHEXT")
            .ok()
            .map(|value| {
                value
                    .split(';')
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(|value| {
                        if value.starts_with('.') {
                            value.to_ascii_lowercase()
                        } else {
                            format!(".{}", value.to_ascii_lowercase())
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let defaults = [".exe", ".cmd", ".bat", ".com"];
        let mut ordered = Vec::new();
        for value in from_env
            .into_iter()
            .chain(defaults.into_iter().map(str::to_string))
        {
            if !ordered.iter().any(|existing| existing == &value) {
                ordered.push(value);
            }
        }
        ordered
    }

    #[cfg(any(windows, test))]
    fn is_windows_batch_file(path: &Path) -> bool {
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| {
                let ext = ext.to_ascii_lowercase();
                ext == "cmd" || ext == "bat"
            })
            .unwrap_or(false)
    }

    #[cfg(any(windows, test))]
    fn claude_cli_js_for_npm_shim(shim_path: &Path) -> Option<PathBuf> {
        let dir = shim_path.parent()?;
        let cli_js = dir
            .join("node_modules")
            .join("@anthropic-ai")
            .join("claude-code")
            .join("cli.js");

        cli_js.is_file().then_some(cli_js)
    }

    #[cfg(any(windows, test))]
    fn claude_native_binary_for_npm_shim(shim_path: &Path) -> Option<PathBuf> {
        let dir = shim_path.parent()?;
        let exe = dir
            .join("node_modules")
            .join("@anthropic-ai")
            .join("claude-code")
            .join("bin")
            .join("claude.exe");

        exe.is_file().then_some(exe)
    }

    #[cfg(any(windows, test))]
    fn node_for_npm_shim(shim_path: &Path) -> Option<PathBuf> {
        let dir = shim_path.parent()?;
        let adjacent_node = dir.join("node.exe");
        if adjacent_node.is_file() {
            return Some(adjacent_node);
        }

        #[cfg(windows)]
        {
            which::which("node").ok()
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    #[cfg(any(windows, test))]
    fn windows_npm_shim_invocation(path: &Path, args: Vec<String>) -> (String, Vec<String>) {
        if !Self::is_windows_batch_file(path) {
            return (path.to_string_lossy().into_owned(), args);
        }

        if let Some(exe) = Self::claude_native_binary_for_npm_shim(path) {
            info!(
                shim = %path.display(),
                command = %exe.display(),
                "claude: Windows npm shim resolved to packaged native binary"
            );
            return (exe.to_string_lossy().into_owned(), args);
        }

        match (
            Self::node_for_npm_shim(path),
            Self::claude_cli_js_for_npm_shim(path),
        ) {
            (Some(node), Some(cli_js)) => {
                let mut effective_args = vec![cli_js.to_string_lossy().into_owned()];
                effective_args.extend(args);
                (node.to_string_lossy().into_owned(), effective_args)
            }
            _ => {
                warn!(
                    command = %path.display(),
                    "claude: Windows npm shim detected but node/cli.js could not be resolved; launching shim directly"
                );
                (path.to_string_lossy().into_owned(), args)
            }
        }
    }
}

impl Default for ClaudeAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl CliToolAdapter for ClaudeAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        &self.caps
    }

    /// `$CLAUDE_CONFIG_DIR/skills`（默认 `~/.claude/skills`，code.claude.com/docs/en/env-vars、skills）。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        crate::discovery::env_or_home("CLAUDE_CONFIG_DIR", ".claude")
            .map(|home| home.join("skills"))
    }

    /// 不读 `.agents/skills`（docs/110 §3）。
    fn project_skill_roots(&self) -> &'static [&'static str] {
        &[".claude/skills"]
    }

    /// `.claude.json` 顶层 `mcpServers`（用户级）。设了 `CLAUDE_CONFIG_DIR` 时文件在那个目录里
    /// （2.1.x 实测 `claude mcp list`），否则是 `~/.claude.json`，不在 `~/.claude/` 下。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        let path = Self::global_claude_config_path_for(
            crate::discovery::env_dir("CLAUDE_CONFIG_DIR"),
            dirs::home_dir(),
        );
        crate::discovery::UserMcpConfig::at(path, crate::discovery::parse_claude_shape)
    }

    fn trusts_registered_directories(&self) -> bool {
        true
    }

    /// 只信任用户登记过的目录；YOLO 与 WSL 启动都不写信任。
    fn prepare_trust(&self, request: &crate::TrustRequest<'_>) {
        match request {
            crate::TrustRequest::RegisteredLocal {
                home,
                launch_dirs,
                registered_dirs,
                config_dirs,
            } => {
                let config_dirs: Vec<PathBuf> = std::env::var_os("CLAUDE_CONFIG_DIR")
                    .map(PathBuf::from)
                    .into_iter()
                    .chain(config_dirs.iter().cloned())
                    .collect();
                crate::claude_trust::trust_registered(
                    home,
                    launch_dirs,
                    registered_dirs,
                    &config_dirs,
                );
            }
            crate::TrustRequest::Wsl { .. } => {}
        }
    }

    /// WSL 启动脚本把命令同步到发行版内的 `~/.claude/commands/ccpanes`。
    fn uninstall_residues(&self) -> Vec<crate::UninstallResidue> {
        use crate::{ResidueBase, ResidueKind, UninstallResidue};
        vec![
            UninstallResidue::host_backup(".claude.json.ccpanes.bak"),
            UninstallResidue::wsl(
                ResidueBase::Home,
                ".claude/commands",
                ResidueKind::CommandsRoot,
            ),
        ]
    }

    /// docs/110 批 0：当前代码的真实注入面（不是目标形态），守卫见 tests/injection_profile_honesty.rs。
    /// - MCP：每会话 `--mcp-config`；隔离时加 `--strict-mcp-config`，且只合并启动档允许的
    ///   `~/.claude.json` server（docs/110 批 3）。
    /// - WSL：只进 HTTP 型工作空间层，远程不带请求头（Partial）；技能经 /mnt `--plugin-dir`。
    fn injection_profile(&self) -> crate::InjectionProfile {
        use crate::injection_profile::*;
        InjectionProfile {
            mcp: McpInjection {
                ccpanes: McpChannel::SessionFile,
                ctl_proxy: true,
                shared: true,
                workspace: true,
                transports: vec![
                    McpTransport::StdioBridge,
                    McpTransport::Http,
                    McpTransport::Sse,
                ],
                remote_headers: true,
                isolation: McpIsolation::Full,
                launch_identity: true,
                hub: true,
            },
            skills: SkillsInjection {
                mount: SkillMount::PluginDir,
                prompt_fallback: false,
                native_sources: vec![NativeSkillSource::Claude, NativeSkillSource::Plugin],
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

    fn permission_request_capability(&self) -> Option<PermissionRequestCapability> {
        Some(PermissionRequestCapability::ClaudeSynchronousHook)
    }

    fn validate_permission_request(
        &self,
        payload: &serde_json::Value,
    ) -> std::result::Result<StructuredPermissionRequest, PermissionRequestValidationError> {
        let event = payload
            .get("hook_event_name")
            .and_then(serde_json::Value::as_str);
        if event != Some("PermissionRequest") {
            return Err(PermissionRequestValidationError::UnsupportedEvent);
        }

        let tool_use_id = validated_permission_string(payload, "tool_use_id")
            .ok_or(PermissionRequestValidationError::MissingToolUseId)?;
        let tool_name = validated_permission_string(payload, "tool_name")
            .ok_or(PermissionRequestValidationError::MissingToolName)?;
        let tool_input = payload
            .get("tool_input")
            .filter(|value| value.is_object())
            .cloned()
            .ok_or(PermissionRequestValidationError::InvalidToolInput)?;

        Ok(StructuredPermissionRequest {
            tool_use_id,
            tool_name,
            tool_input,
        })
    }

    fn detect(&self) -> CliToolInfo {
        let mut info = self.info().clone();
        match Self::resolve_claude_path() {
            Ok(path) => {
                info.installed = true;
                info.path = Some(path.to_string_lossy().into_owned());
                info.version =
                    crate::run_with_timeout(&path, &info.version_args, Duration::from_secs(5));
            }
            Err(_) => {
                info.installed = false;
            }
        }
        info.capabilities = Some(self.capabilities().clone());
        info
    }

    fn global_commands_dir(&self) -> Option<std::path::PathBuf> {
        dirs::home_dir().map(|h| h.join(".claude").join("commands"))
    }

    fn global_skills_dir(&self) -> Option<std::path::PathBuf> {
        dirs::home_dir().map(|h| h.join(".claude").join("skills"))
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
        let settings_path = Self::get_settings_path(project_path);
        let settings = Self::read_settings(&settings_path)?;
        Ok(HOOK_DEFS
            .iter()
            .map(|def| ProjectHookStatus {
                name: def.name.to_string(),
                label: def.label.to_string(),
                enabled: Self::hook_enabled_in_settings(&settings, def),
                supported: true,
                reason: None,
            })
            .collect())
    }

    fn sync_project_hooks(
        &self,
        project_path: &Path,
        hook_binary_path: Option<&Path>,
        desired: &HashMap<String, bool>,
    ) -> Result<()> {
        // settings.local.json 是 read-modify-write：多 pane 同项目并发启动会
        // 互相覆盖（丢 hook 条目）。进程内锁对齐 codex TRUST_CONFIG_WRITE_LOCK。
        use std::sync::{Mutex, OnceLock};
        static SETTINGS_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let _guard = SETTINGS_WRITE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .map_err(|_| anyhow!("Claude settings write lock is poisoned"))?;

        let settings_path = Self::get_settings_path(project_path);
        let mut settings = Self::read_settings(&settings_path)?;

        let hooks = settings
            .as_object_mut()
            .ok_or_else(|| anyhow!("settings.local.json root is not an object"))?
            .entry("hooks")
            .or_insert_with(|| serde_json::json!({}));
        let hooks_obj = hooks
            .as_object_mut()
            .ok_or_else(|| anyhow!("settings.local.json hooks is not an object"))?;

        let any_enabled = HOOK_DEFS
            .iter()
            .any(|def| desired.get(def.name).copied().unwrap_or(true));
        if any_enabled && hook_binary_path.is_none() {
            return Err(anyhow!("cc-panes-cli-hook binary not found"));
        }

        for def in HOOK_DEFS {
            if desired.get(def.name).copied().unwrap_or(true) {
                let command = Self::build_hook_command(
                    hook_binary_path.expect("checked above when any hook enabled"),
                    def,
                );
                let entry = serde_json::json!({
                    "matcher": def.matcher,
                    "hooks": [{
                        "type": "command",
                        "command": command,
                        "timeout": def.timeout,
                        "async": def.event != "PermissionRequest"
                    }]
                });
                Self::merge_ccpanes_hook_entry(hooks_obj, def, entry);
            } else {
                // 仅精确剔除该 def 对应的 ccpanes hook entry，保留同 event 其他 ccpanes hook
                Self::unregister_ccpanes_hook_entries_for_def(hooks_obj, def);
            }
        }

        hooks_obj.retain(|_, value| {
            value
                .as_array()
                .map(|items| !items.is_empty())
                .unwrap_or(true)
        });
        Self::write_settings(&settings_path, &settings)?;
        Self::cleanup_legacy_python_scripts(project_path);
        Ok(())
    }

    fn project_hooks_need_command_upgrade(&self, project_path: &Path) -> Result<bool> {
        let settings_path = Self::get_settings_path(project_path);
        if !settings_path.exists() {
            return Ok(false);
        }

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(settings_path)?)?;
        Ok(settings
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
        let settings_path = Self::get_settings_path(project_path);
        if !settings_path.exists() {
            return Ok(Vec::new());
        }

        let content = fs::read_to_string(&settings_path)?;
        let mut settings: serde_json::Value = serde_json::from_str(&content)?;
        let Some(hooks_obj) = settings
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
        Self::write_settings(&settings_path, &settings)?;
        Ok(vec![settings_path])
    }

    fn launch_args(&self, input: &LaunchArgsInput<'_>) -> Result<LaunchArgs> {
        let options = input.adapter_options;
        let mut args = Vec::new();
        push_model(&mut args, input);
        if let Some(path) = input.settings_path.as_ref() {
            push_flag(&mut args, "--settings", path);
        }
        crate::push_claude_session_args(
            &mut args,
            options,
            input.resume_id,
            input.issued_session_id,
        )?;
        // 多目录模式：workspace_path 存在时 project_path 作为 --add-dir
        if input.workspace_path.is_some() {
            push_flag(&mut args, "--add-dir", input.project_path);
        }
        if let Some(path) = input.mcp_config_path.as_ref() {
            push_flag(&mut args, "--mcp-config", path);
        }
        // 隔离（docs/110 批 3）：`--strict-mcp-config` 让 Claude 只用 `--mcp-config` 里的 server，
        // 忽略 `~/.claude.json`（user / local scope）、项目 `.mcp.json` 与其余来源。没有生成
        // `--mcp-config`（启动档 MCP 全关）时同样要传——此时会话一个 MCP 都不加载，这正是全关。
        if input.isolate_mcp {
            args.push("--strict-mcp-config".to_string());
        }
        if let Some(prompt) = input.append_system_prompt {
            push_flag(&mut args, "--append-system-prompt", prompt);
        }
        // CC-Panes 内置 skill 按会话挂载：每个根目录本身是一个合法 Claude 插件
        // （`<root>/.claude-plugin/plugin.json` + `<root>/skills/<name>/SKILL.md`），
        // 因此不需要向 ~/.claude/skills 复制任何东西。
        for plugin_dir in input.skill_mounts.iter().filter_map(|dir| nonblank(dir)) {
            push_flag(&mut args, "--plugin-dir", plugin_dir);
        }
        if input.yolo_mode {
            Self::push_yolo_mode_arg(&mut args);
        }
        if crate::verbose_from_options(options) {
            args.push("--verbose".to_string());
        }
        if let Some(max_turns) = crate::max_turns_from_options(options) {
            push_flag(&mut args, "--max-turns", max_turns.to_string());
        }
        // extraArgs 必须插在 `--` 分隔符之前，否则会被当作 prompt 文本
        args.extend(crate::extra_args_from_options(options));
        // 位置参数：初始用户 prompt（必须在所有 --option 之后）
        // 使用 `--` 分隔符防止 prompt 被误解析为 flag 值
        if let Some(prompt) = input.initial_prompt {
            push_flag(&mut args, "--", prompt);
        }

        // effort → 思考预算：Claude 无 --effort flag，经 MAX_THINKING_TOKENS 注入
        let mut env = BTreeMap::new();
        if let Some(tokens) = crate::effort_from_options(options)
            .and_then(|effort| crate::claude_max_thinking_tokens(&effort))
        {
            env.insert("MAX_THINKING_TOKENS".to_string(), tokens.to_string());
        }

        let mut unsupported = Vec::new();
        if input.settings_path.is_none() {
            unsupported.push(LaunchOption::NativeSettings);
        }
        Ok(LaunchArgs {
            args,
            env,
            dropped: input.dropped(&unsupported),
        })
    }

    fn build_command(&self, ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        let mut input = LaunchArgsInput::local(ctx);
        input.settings_path = Self::generate_provider_settings(ctx)?;
        input.isolate_mcp = ctx.disable_unlisted_mcp_servers;
        input.skill_mounts = ctx.skill_mount_paths.clone();

        // MCP 配置注入
        if ctx.skip_mcp {
            info!(
                session_id = %ctx.session_id,
                "claude: skip_mcp=true, skipping MCP config injection"
            );
        } else if let Some(mcp_config_path) = self.generate_mcp_config(ctx) {
            info!(
                session_id = %ctx.session_id,
                mcp_config = %mcp_config_path,
                "claude: MCP config injected"
            );
            input.mcp_config_path = Some(mcp_config_path);
        } else if ctx.wants_ccpanes_mcp()
            && (crate::mcp_proxy_invocation(ctx).is_some()
                || (ctx.orchestrator_port.is_some() && ctx.orchestrator_token.is_some()))
        {
            return Err(anyhow!(
                "Failed to create per-session Claude MCP configuration; launch cancelled"
            ));
        } else {
            warn!(
                session_id = %ctx.session_id,
                "claude: no MCP config generated (orchestrator not running?)"
            );
        }

        let launch = build_launch_args(self, &ctx.session_id, &input)?;
        let args = launch.args;
        let env_inject = launch.env.into_iter().collect();

        let command;
        #[cfg(windows)]
        // 覆盖值若是裸命令名，仍要按 PATHEXT 解析；否则会命中 npm 的无扩展名
        // sh shim（`[cliLaunchers.overrides.claude] command = "claude"` 实测如此），
        // spawn 直接报 os error 193。
        let args = if let Some(override_command) = ctx.resolved_override_public() {
            command = override_command;
            args
        } else {
            let path = Self::resolve_claude_path()?;
            let (resolved_command, resolved_args) = Self::windows_npm_shim_invocation(&path, args);
            command = resolved_command;
            resolved_args
        };

        #[cfg(not(windows))]
        {
            command = ctx.resolve_command(&self.info.executable)?;
        }

        info!(
            session_id = %ctx.session_id,
            command = %command,
            args = ?crate::redact_args_for_log(&args),
            "claude: build_command result"
        );

        Ok(CliCommandResult {
            command,
            args,
            env_remove: vec![
                "CLAUDECODE".to_string(),
                // app 若被从 Claude 会话内启动，此标记会穿透到每个 PTY，
                // 新会话被误判为子会话并关闭 transcript 保存
                "CLAUDE_CODE_CHILD_SESSION".to_string(),
            ],
            env_inject,
        })
    }

    // ============ cc-pane 抽象事件映射 ============
    //
    // Claude Code 几乎覆盖所有 cc-pane 事件（约 100% 继承），只 InstructionsLoaded /
    // PostToolBatch 等少数无对应。这里只声明 cc-pane 关心的 10 个事件。

    fn hook_stdout_writes_terminal(&self) -> bool {
        true
    }

    fn decode_hook(&self, payload: &serde_json::Value) -> crate::HookInfo {
        use crate::hook_turn::text_field;
        crate::HookInfo {
            prompt: text_field(payload, &["prompt"]),
            prompt_id: text_field(payload, &["prompt_id"]),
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
            CcPaneEvent::SessionResume => Some(NativeHookBinding::new(
                "SessionStart",
                Some("resume|compact|clear"),
                10,
            )),
            CcPaneEvent::SessionEnd => Some(NativeHookBinding::new("SessionEnd", None, 5)),
            CcPaneEvent::PromptBefore => Some(NativeHookBinding::new("UserPromptSubmit", None, 10)),
            CcPaneEvent::ToolBefore(matcher) => Some(NativeHookBinding::new(
                "PreToolUse",
                self.render_cc_pane_tool_matcher(matcher).as_deref(),
                60,
            )),
            CcPaneEvent::ToolAfter(matcher) => Some(NativeHookBinding::new(
                "PostToolUse",
                self.render_cc_pane_tool_matcher(matcher).as_deref(),
                5,
            )),
            CcPaneEvent::TurnEnd => Some(NativeHookBinding::new("Stop", None, 10)),
            CcPaneEvent::BeforeCompact => Some(NativeHookBinding::new(
                "PreCompact",
                Some("manual|auto"),
                15,
            )),
            // 与 HOOK_DEFS 的 state-waiting-input 保持同一口径（那里有为什么只留两类的说明）。
            CcPaneEvent::WaitingInput => Some(NativeHookBinding::new(
                "Notification",
                Some("permission_prompt|elicitation_dialog"),
                5,
            )),
            CcPaneEvent::Error => Some(NativeHookBinding::new("StopFailure", None, 5)),
        }
    }

    fn render_cc_pane_tool_matcher(&self, matcher: &ToolMatcher) -> Option<String> {
        // Claude Code 的 matcher 语义：
        //   - 仅含字母数字/_/| 的字符串走精确匹配（如 "Bash" 或 "Edit|Write"）
        //   - 其他字符当 JS 正则
        //   - hook handler 的 `if` 字段支持 permission 规则语法（如 "Bash(rm -rf*)"），
        //     但 hook 配置里的 matcher 不支持。这里只渲染 tool_name 维度，
        //     path_glob / bash_cmd_prefix 留给 hook 子命令在 stdin 解析时自己判断。
        let tool_str = match matcher.tool {
            ToolKind::Any => return None, // None = 匹配全部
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
#[path = "claude_tests.rs"]
mod tests;
