//! Engine registry and local launch resolution shared by both ACP hosts.
use crate::services::AcpLaunchSpec;
use crate::utils::{orchestrator_manifest, AppError, AppPaths, AppResult};
use cc_cli_adapters::{resolve_executable, rewrite_windows_npm_shim};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

struct AcpEngineSpec {
    id: &'static str,
    label: &'static str,
    /// Executable resolved through the standard CLI resolution chain.
    executable: &'static str,
    args: &'static [&'static str],
    /// What the user must install for this engine to become available.
    requirement: &'static str,
    /// Extra environment variables the adapter needs (e.g. Muse's ACP opt-in).
    env: &'static [(&'static str, &'static str)],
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
    let mut engines: Vec<ResolvedEngine> = ACP_ENGINES
        .iter()
        .map(|engine| ResolvedEngine {
            id: engine.id.to_string(),
            label: engine.label.to_string(),
            executable: engine.executable.to_string(),
            args: engine.args.iter().map(|arg| arg.to_string()).collect(),
            requirement: engine.requirement.to_string(),
            env: engine
                .env
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect(),
        })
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
pub(crate) const CLAUDE_ACP_PACKAGE: &str = "@agentclientprotocol/claude-agent-acp@0.70.0";

const ACP_ENGINES: &[AcpEngineSpec] = &[
    AcpEngineSpec {
        // 引擎列表里唯一的「Codex」：原生 App Server 优先，起不来自动改走下面的
        // `codex`（ACP 桥）。id 兼容决策见 acp_chat_commands/launch.rs 文件头。
        id: "codex-app-server",
        label: "Codex",
        executable: "codex",
        args: &["app-server", "--listen", "stdio://"],
        requirement: "Logged-in Codex CLI",
        env: &[],
    },
    AcpEngineSpec {
        id: "claude",
        label: "Claude Code",
        executable: "npx",
        args: &["-y", CLAUDE_ACP_PACKAGE],
        requirement: "npm (npx) + logged-in Claude Code",
        env: &[],
    },
    AcpEngineSpec {
        id: "codex",
        label: "Codex (ACP)",
        executable: "npx",
        args: &["-y", "@agentclientprotocol/codex-acp@2.2.2"],
        requirement: "npm (npx) + logged-in Codex CLI",
        env: &[],
    },
    AcpEngineSpec {
        id: "grok",
        label: "Grok Build",
        executable: "grok",
        args: &["agent", "stdio"],
        requirement: "xAI Grok CLI (native ACP)",
        env: &[],
    },
    AcpEngineSpec {
        id: "gemini",
        label: "Gemini CLI",
        executable: "gemini",
        args: &["--acp"],
        requirement: "Google Gemini CLI (native ACP)",
        env: &[],
    },
    AcpEngineSpec {
        id: "qwen",
        label: "Qwen Code",
        executable: "qwen",
        args: &["--acp"],
        requirement: "Qwen Code CLI (native ACP)",
        env: &[],
    },
    AcpEngineSpec {
        id: "opencode",
        label: "OpenCode",
        executable: "opencode",
        args: &["acp"],
        requirement: "OpenCode CLI (native ACP)",
        env: &[],
    },
    AcpEngineSpec {
        id: "copilot",
        label: "GitHub Copilot",
        executable: "copilot",
        args: &["--acp", "--stdio"],
        requirement: "GitHub Copilot CLI (native ACP)",
        env: &[],
    },
    AcpEngineSpec {
        id: "cursor",
        label: "Cursor Agent",
        executable: "cursor-agent",
        args: &["acp"],
        requirement: "Cursor CLI (native ACP)",
        env: &[],
    },
    AcpEngineSpec {
        id: "kimi",
        label: "Kimi CLI",
        executable: "kimi",
        args: &["acp"],
        requirement: "Kimi CLI (native ACP)",
        env: &[],
    },
    AcpEngineSpec {
        id: "pi",
        label: "Pi",
        executable: "npx",
        args: &["-y", "pi-acp@0.0.33"],
        requirement: "npm (npx) + configured Pi",
        env: &[],
    },
    AcpEngineSpec {
        id: "jcode",
        label: "Jcode",
        executable: "jcode",
        args: &["acp"],
        requirement: "Jcode CLI (native ACP)",
        env: &[],
    },
    AcpEngineSpec {
        id: "kiro",
        label: "Kiro",
        executable: "kiro-cli",
        // V3 引擎才说 ACP；`--auth-method=cli` 让访问令牌留在 Kiro 自己手里（同 T3 Code）。
        args: &["acp", "--agent-engine=v3", "--auth-method=cli"],
        requirement: "Kiro CLI (curl -fsSL https://cli.kiro.dev/install | bash; kiro-cli login)",
        env: &[],
    },
    AcpEngineSpec {
        id: "fx",
        label: "fx",
        executable: "fx",
        args: &["acp"],
        requirement: "fx >= 0.0.13 (curl -fsSL https://fx.sh/setup.sh | bash; fx login)",
        env: &[],
    },
    AcpEngineSpec {
        id: "muse",
        label: "Muse Code",
        executable: "muse",
        args: &["acp"],
        requirement: "Meta Muse Code CLI (muse login)",
        // Muse 的 ACP 仍是实验开关（ACP 官方注册表条目同样注入它）。
        env: &[("MUSE_EXPERIMENTAL_ACP", "on")],
    },
    // `agy acp`：官方文档 antigravity.google/docs/cli/acp 的原生 ACP 服务端
    // （stdin/stdout JSON-RPC，复用交互 agy 的登录态，未登录时 `agy acp --login`）。
    AcpEngineSpec {
        id: "antigravity",
        label: "Antigravity",
        executable: "agy",
        args: &["acp"],
        requirement: "Antigravity CLI (native ACP, signed in)",
        env: &[],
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
        env: &[],
    },
    AcpEngineSpec {
        id: "openclaw",
        label: "OpenClaw",
        executable: "openclaw",
        args: &["acp"],
        requirement: "OpenClaw CLI (native ACP)",
        env: &[],
    },
];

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

/// 内置引擎 id（ACP 注册表测试用它校验「内置别名」都指向真实引擎）。
pub fn built_in_engine_ids() -> impl Iterator<Item = &'static str> {
    ACP_ENGINES.iter().map(|engine| engine.id)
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
        env: engine.env.clone(),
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
mod ccpanes_mcp_server_tests {
    use super::ccpanes_mcp_server;

    #[test]
    fn chat_mcp_url_names_the_calling_chat() {
        let server = ccpanes_mcp_server(4000, "tok", "tab-1 /x");
        assert_eq!(
            server["url"],
            "http://127.0.0.1:4000/mcp?token=tok&acpChatId=tab-1%20%2Fx"
        );
        let anonymous = ccpanes_mcp_server(4000, "tok", "  ");
        assert_eq!(anonymous["url"], "http://127.0.0.1:4000/mcp?token=tok");
    }
}
