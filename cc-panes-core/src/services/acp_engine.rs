//! Engine registry and local launch resolution shared by both ACP hosts.
use crate::services::AcpLaunchSpec;
use crate::utils::{orchestrator_manifest, AppError, AppPaths, AppResult};
use cc_cli_adapters::{descriptor, resolve_executable, rewrite_windows_npm_shim};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// 没有适配器的内置引擎。有适配器的 CLI 在自己的 descriptor 里声明 ACP 命令（docs/124）。
struct AcpEngineSpec {
    id: &'static str,
    label: &'static str,
    /// Executable resolved through the standard CLI resolution chain.
    executable: &'static str,
    args: &'static [&'static str],
    /// What the user must install for this engine to become available.
    requirement: &'static str,
    /// ACP 官方注册表里的 id。
    registry_id: Option<&'static str>,
}

/// 用户自定义引擎（`<data>/agent-chats/engines.json`）：接任何 ACP agent 的
/// 零维护逃生阀——ACP 注册表 40+ 家，差别只剩启动命令，不值得硬编码成表。
/// 与内置同 id 时忽略自定义（内置的 pin 版本与说明是被验证过的）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CustomAcpEngine {
    id: String,
    label: String,
    executable: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    requirement: Option<String>,
    #[serde(default)]
    env: std::collections::BTreeMap<String, String>,
}

/// 内置 + 自定义合并后的统一形态。pub 是给 automation_service 复用引擎解析
/// 链（同一份注册表、同一条 npm shim 改写路径）。
#[derive(Debug, Clone)]
pub struct ResolvedEngine {
    pub id: String,
    pub label: String,
    pub executable: String,
    pub args: Vec<String>,
    pub requirement: String,
    pub env: Vec<(String, String)>,
}

fn custom_engines_path(app_paths: &AppPaths) -> std::path::PathBuf {
    app_paths
        .data_dir()
        .join("agent-chats")
        .join("engines.json")
}

fn load_custom_engines(app_paths: &AppPaths) -> Vec<CustomAcpEngine> {
    let path = custom_engines_path(app_paths);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    match serde_json::from_str::<Vec<CustomAcpEngine>>(&raw) {
        Ok(engines) => engines
            .into_iter()
            .filter(|engine| !engine.id.trim().is_empty() && !engine.executable.trim().is_empty())
            .collect(),
        Err(error) => {
            // 配置写坏不能让整个引擎列表消失——忽略并落日志。
            tracing::warn!(error = %error, path = %path.display(), "invalid agent-chats/engines.json");
            Vec::new()
        }
    }
}

pub fn resolved_engines(app_paths: &AppPaths) -> Vec<ResolvedEngine> {
    let mut engines: Vec<ResolvedEngine> = ENGINE_ORDER
        .iter()
        .filter_map(|id| built_in_engine(id))
        .collect();
    for custom in load_custom_engines(app_paths) {
        if engines.iter().any(|engine| engine.id == custom.id) {
            continue;
        }
        engines.push(ResolvedEngine {
            requirement: custom
                .requirement
                .unwrap_or_else(|| format!("custom engine: {}", custom.executable)),
            id: custom.id,
            label: custom.label,
            executable: custom.executable,
            args: custom.args,
            env: custom.env.into_iter().collect(),
        });
    }
    engines
}

// 引擎清单原则：只收 CC-Panes 用户环境里真实出现过的 CLI（适配器体系同款），
// 不搞启动表数量竞赛（docs/55 H6）。原生 ACP 的解析本地二进制即可用；
// 桥接型（npx 包）pin 版本防远端发布改协议。
pub(crate) use cc_cli_adapters::CLAUDE_ACP_PACKAGE;

/// 内置引擎的展示顺序。
const ENGINE_ORDER: &[&str] = &[
    "codex-app-server",
    "claude",
    "codex",
    "grok",
    "gemini",
    "qwen",
    "opencode",
    "copilot",
    "cursor",
    "kimi",
    "pi",
    "jcode",
    "kiro",
    "fx",
    "muse",
    "antigravity",
    "dsh",
    "openclaw",
];

const EXTRA_ENGINES: &[AcpEngineSpec] = &[
    AcpEngineSpec {
        // 引擎列表里唯一的「Codex」：原生 App Server 优先，起不来自动改走
        // `codex`（ACP 桥）。id 兼容决策见 acp_chat_commands/launch.rs 文件头。
        id: "codex-app-server",
        label: "Codex",
        executable: "codex",
        args: &["app-server", "--listen", "stdio://"],
        requirement: "Logged-in Codex CLI",
        registry_id: None,
    },
    AcpEngineSpec {
        id: "qwen",
        label: "Qwen Code",
        executable: "qwen",
        args: &["--acp"],
        requirement: "Qwen Code CLI (native ACP)",
        registry_id: Some("qwen-code"),
    },
    AcpEngineSpec {
        id: "copilot",
        label: "GitHub Copilot",
        executable: "copilot",
        args: &["--acp", "--stdio"],
        requirement: "GitHub Copilot CLI (native ACP)",
        registry_id: Some("github-copilot-cli"),
    },
    // DeepSeek Harness：`acp` 是随包 profile（ACP stdio）。真正的启动描述
    // （合格的 Node、隔离的 $DSH_HOME、Provider / skills 注入）由 `dsh::prepare` 补齐。
    AcpEngineSpec {
        id: "dsh",
        label: "DeepSeek Harness",
        executable: "dsh",
        args: &["--profile", "acp"],
        requirement:
            "DeepSeek Harness (npm i -g @deepseek-ai/dsh; Node per its engines.node, >= 24.9)",
        registry_id: None,
    },
    AcpEngineSpec {
        id: "openclaw",
        label: "OpenClaw",
        executable: "openclaw",
        args: &["acp"],
        requirement: "OpenClaw CLI (native ACP)",
        registry_id: None,
    },
];

fn built_in_engine(id: &str) -> Option<ResolvedEngine> {
    let owned = |args: &[&str]| args.iter().map(|arg| arg.to_string()).collect();
    if let Some(engine) = EXTRA_ENGINES.iter().find(|engine| engine.id == id) {
        return Some(ResolvedEngine {
            id: engine.id.to_string(),
            label: engine.label.to_string(),
            executable: engine.executable.to_string(),
            args: owned(engine.args),
            requirement: engine.requirement.to_string(),
            env: Vec::new(),
        });
    }
    let cli = cc_cli_adapters::descriptor_for(id)?;
    let acp = cli.acp.as_ref()?;
    let (executable, args) = cli.acp_command()?;
    Some(ResolvedEngine {
        id: cli.id.to_string(),
        label: acp.label.to_string(),
        executable: executable.to_string(),
        args: owned(&args),
        requirement: acp.requirement.to_string(),
        env: acp
            .env
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect(),
    })
}

/// ACP 官方注册表 id → 已内置的引擎 id。
pub fn built_in_engine_for_registry_id(registry_id: &str) -> Option<&'static str> {
    descriptor::ALL
        .iter()
        .filter_map(|cli| Some((cli.acp.as_ref()?.registry_id?, cli.id)))
        .chain(
            EXTRA_ENGINES
                .iter()
                .filter_map(|engine| Some((engine.registry_id?, engine.id))),
        )
        .find_map(|(registry, engine)| (registry == registry_id).then_some(engine))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpEngineInfo {
    pub id: String,
    pub label: String,
    pub available: bool,
    pub requirement: String,
    /// 可接收哪个 CLI 的运行配置（`codex` / `claude`）；缺失 = 此引擎不支持运行配置。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_profile_cli: Option<String>,
}

/// 内置引擎 id，按展示顺序。
pub fn built_in_engine_ids() -> impl Iterator<Item = &'static str> {
    ENGINE_ORDER.iter().copied()
}

pub fn engine_spec(app_paths: &AppPaths, engine_id: &str) -> AppResult<ResolvedEngine> {
    resolved_engines(app_paths)
        .into_iter()
        .find(|engine| engine.id == engine_id)
        .ok_or_else(|| {
            AppError::coded(
                "ACP_ENGINE_UNKNOWN",
                format!("Unknown ACP engine: {engine_id}"),
            )
        })
}

/// 用户自定义的启动命令 → ACP 桥接包认的环境变量（`AcpDescriptor::executable_env`）。桥接包没有
/// 这个变量、命令解析不到、或 Windows 上不是能直接 spawn 的 `.exe`（npm 的 `.cmd` shim）时返回
/// None，桥接包照旧用自带的程序。
pub(crate) fn cli_executable_env(cli_id: &str, command: &str) -> Option<(String, String)> {
    let key = executable_env_key(cli_id)?;
    let path = match resolve_executable(command) {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!(cli_id, error = %error, "custom CLI command not found; Agent Chat uses the bundled one");
            return None;
        }
    };
    let spawnable = !cfg!(windows)
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    spawnable.then(|| (key.to_string(), path.to_string_lossy().into_owned()))
}

fn executable_env_key(cli_id: &str) -> Option<&'static str> {
    descriptor::descriptor_for(cli_id)?.acp?.executable_env
}

/// 设置里的「CLI 启动命令」（`[cliLaunchers.overrides.<cli>]`），与终端启动同一项。
/// 直接读设置文件：自动化 / Bot / daemon 的启动路径手里都没有 SettingsService。
fn configured_cli_command(cli_id: &str) -> Option<String> {
    if cfg!(test) {
        return None; // 单测不读开发机上的真实设置
    }
    let raw = std::fs::read_to_string(crate::utils::app_config_dir().join("config.toml")).ok()?;
    let settings: crate::models::settings::AppSettings = toml::from_str(&raw).ok()?;
    settings
        .cli_launchers
        .command_for(cli_id)
        .map(str::to_string)
}

pub fn resolve_engine_launch(engine: &ResolvedEngine, cwd: &str) -> AppResult<AcpLaunchSpec> {
    let executable = match resolve_executable(&engine.executable) {
        Ok(executable) => executable,
        // dsh 的程序由 `dsh::prepare` 另行解析（可能来自 cliLaunchers 覆盖、
        // 且要换成合格的 Node），PATH 上找不到不代表起不来。
        Err(_) if engine.id == "dsh" => std::path::PathBuf::from(&engine.executable),
        Err(error) => {
            return Err(AppError::coded(
                "ACP_ENGINE_UNAVAILABLE",
                format!(
                    "{} is not available ({}): {error}",
                    engine.label, engine.requirement
                ),
            ))
        }
    };
    let mut env = engine.env.clone();
    let unset = executable_env_key(&engine.id)
        .is_some_and(|wanted| !env.iter().any(|(key, _)| key == wanted));
    if unset {
        env.extend(
            configured_cli_command(&engine.id)
                .and_then(|command| cli_executable_env(&engine.id, &command)),
        );
    }
    let args = engine.args.clone();
    let (command, args) = rewrite_windows_npm_shim(executable.to_string_lossy().into_owned(), args);
    Ok(AcpLaunchSpec {
        engine_id: engine.id.clone(),
        command,
        args,
        cwd: cwd.to_string(),
        // 由 start 命令按 orchestrator 存活状态补充。
        mcp_servers: Vec::new(),
        resume_acp_session_id: None,
        fork_acp_session_id: None,
        auto_approve_kinds: Vec::new(),
        remote: None,
        env,
        env_remove: Vec::new(),
        launch_profile_id: None,
        transport_fallback: None,
    })
}

/// CC-Panes 自己的 orchestrator MCP（http 形态）。orchestrator 未运行时返回
/// 空——chat 照常可用，只是 agent 拿不到 ccpanes 工具面。
///
/// 地址带上 `acpChatId=<chat_id>`：chat 没有 PTY / launchId，orchestrator 只能凭它
/// 认出调用方是哪个对话（dispatch_task 据此把对话记成 worker 的 master；Bot 组网
/// 工具据此接力 traceId / hops，docs/112 §5.4）。
pub fn ccpanes_mcp_servers(app_paths: &AppPaths, chat_id: &str) -> Vec<Value> {
    match orchestrator_manifest::read_endpoint(app_paths.data_dir()) {
        Some((port, token)) => vec![ccpanes_mcp_server(port, &token, chat_id)],
        None => Vec::new(),
    }
}

fn ccpanes_mcp_server(port: u16, token: &str, chat_id: &str) -> Value {
    let mut url = format!("http://127.0.0.1:{port}/mcp?token={token}");
    let chat_id = chat_id.trim();
    if !chat_id.is_empty() {
        url.push_str("&acpChatId=");
        url.push_str(&urlencoding::encode(chat_id));
    }
    json!({
        "type": "http",
        "name": "ccpanes",
        "url": url,
        "headers": [],
    })
}

/// Native profile resolution and desktop sign-in are kept on the desktop.
/// The daemon never changes a Claude login or reads the DSH provider store.
pub fn desktop_required(id: &str) -> bool {
    matches!(id, "claude" | "dsh")
}

#[cfg(test)]
#[path = "acp_engine_ccpanes_mcp_server_tests.rs"]
mod ccpanes_mcp_server_tests;

#[cfg(test)]
#[path = "acp_engine_engine_table_tests.rs"]
mod engine_table_tests;
