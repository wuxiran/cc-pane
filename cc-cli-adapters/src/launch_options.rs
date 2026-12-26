//! adapter options 的键名与解析 helper

use crate::CliAdapterContext;
use std::collections::HashMap;
use std::path::Path;

/// adapter option 键：Codex 轻量模式（`tui.animations=false` + `tui.auto_recap=false`）。
/// 由 CC-Panes `[performance].codexLightweightEnabled` 下发，启动档 / 请求可显式覆盖。
pub const CODEX_LIGHTWEIGHT_OPTION: &str = "codexLightweight";
/// adapter option 键：Codex 低配模式（`agents.max_concurrent_threads_per_session=2`）。
pub const CODEX_LOW_SPEC_OPTION: &str = "codexLowSpecMode";

/// Internal adapter option: JSON array of registered roots (the workspace root and its projects,
/// plus the launched project path). Project-file MCP is only ever written into one of these
/// (see [`CliAdapterContext::registered_roots`]).
pub const REGISTERED_ROOTS_OPTION: &str = "__ccpanesRegisteredRoots";

/// Internal adapter option: the explicit launch cwd the terminal service spawns the CLI in
/// (only set when it differs from the workspace / project fallback). Read via
/// [`CliAdapterContext::launch_dir`].
pub const LAUNCH_CWD_OPTION: &str = "__ccpanesLaunchCwd";

/// Internal adapter option: outcome of the launch-time project hook sync into
/// [`CliAdapterContext::launch_dir`] — `"synced"`, `"skipped"` (the launch profile turned hook
/// sync off) or `"failed"` (error / timeout). Adapters that materialize hooks per session
/// (Antigravity) must not reuse a cache the sync did not just confirm.
pub const PROJECT_HOOKS_SYNC_OPTION: &str = "__ccpanesProjectHooksSync";

/// Internal adapter option: absolute path of the `cc-panes-cli-hook` binary of the running
/// install. Adapters that generate hook commands at build time read it here instead of keeping
/// a path in a cache that outlives upgrades.
pub const HOOK_BINARY_OPTION: &str = "__ccpanesHookBinary";

/// Internal adapter option: the model id selected for this launch.
pub const MODEL_ID_OPTION: &str = "__ccpanesModelId";

/// Internal adapter option carrying the resolved managed Provider environment.
/// The value may contain credentials and must never be logged or forwarded to CLI arguments.
pub const MANAGED_PROVIDER_ENV_OPTION: &str = "__ccpanesProviderEnv";

/// Internal adapter option carrying only the environment variables the user filled in on the
/// Provider / account (already merged; a subset of [`MANAGED_PROVIDER_ENV_OPTION`]). Adapters
/// that rewrite the managed environment themselves must re-apply these last: user-filled values
/// win over generated ones. May contain sensitive values; never log or forward to CLI arguments.
pub const MANAGED_PROVIDER_CUSTOM_ENV_OPTION: &str = "__ccpanesProviderCustomEnv";

/// Internal adapter option: the CLI home (`CODEX_HOME`, `CLAUDE_CONFIG_DIR`, …) this session's own
/// environment points at. Set only when the launch environment names one.
pub const SESSION_HOME_OPTION: &str = "__ccpanesSessionHome";

/// Internal adapter option: where the session index last saw the transcript of the Claude
/// session being resumed (`<config>/projects/<project>/<id>.jsonl`). The launch copies it into
/// the config dir this launch will actually read when that dir lacks it (the session may have
/// been created by another launcher with its own `CLAUDE_CONFIG_DIR`). Caller-supplied: shape is
/// validated before use, and it is never forwarded to the CLI.
pub const RESUME_TRANSCRIPT_HINT_OPTION: &str = "__ccpanesResumeTranscriptHint";

/// Internal adapter option: merged native Codex config leaves (provider ← profile fragments),
/// a JSON array of `key=value` strings with TOML literal values. Each becomes one `-c` flag.
/// Never contains secrets (fragments reject secret-like keys on save).
pub const NATIVE_CODEX_CONFIG_OPTION: &str = "__ccpanesNativeCodexConfig";

/// Internal adapter option: merged native Claude settings (provider ← profile fragments) as a
/// JSON object, merged into the per-session `--settings` file. Generated env wins on conflicts.
pub const NATIVE_CLAUDE_SETTINGS_OPTION: &str = "__ccpanesNativeClaudeSettings";

/// `-c` flags for [`NATIVE_CODEX_CONFIG_OPTION`] (empty when absent). Shared by the local
/// adapter, the WSL launch script and the SSH remote command.
pub fn native_codex_config_args(options: &HashMap<String, serde_json::Value>) -> Vec<String> {
    options
        .get(NATIVE_CODEX_CONFIG_OPTION)
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .filter(|item| item.contains('='))
                .flat_map(|item| ["-c".to_string(), item.to_string()])
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpProxyInvocation {
    pub command: String,
    pub args: Vec<String>,
}

/// 从 adapter options 构造 mcp-proxy 调用。只有显式启用且 sidecar 路径为
/// 绝对路径时生效；本地 adapter 与 WSL 启动链共用这份参数契约。
pub fn mcp_proxy_invocation_from_options(
    adapter_options: &HashMap<String, serde_json::Value>,
    data_dir: &Path,
    launch_id: Option<&str>,
) -> Option<McpProxyInvocation> {
    let enabled = adapter_options
        .get("mcpProxyEnabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if !enabled {
        return None;
    }
    let command = adapter_options
        .get("mcpProxyCommand")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    if !Path::new(command).is_absolute() {
        return None;
    }
    let mut args = vec![
        "--data-dir".to_string(),
        data_dir.to_string_lossy().into_owned(),
        "mcp-proxy".to_string(),
    ];
    if let Some(launch_id) = launch_id {
        args.push("--launch-id".to_string());
        args.push(launch_id.to_string());
    }
    Some(McpProxyInvocation {
        command: command.to_string(),
        args,
    })
}

pub(crate) fn mcp_proxy_invocation(ctx: &CliAdapterContext) -> Option<McpProxyInvocation> {
    mcp_proxy_invocation_from_options(
        &ctx.adapter_options,
        &ctx.data_dir,
        ctx.launch_id.as_deref(),
    )
}

/// adapter_options 约定键（effort/extraArgs/verbose/maxTurns）的解析 helper，
/// 供 claude/codex adapter 与 WSL 命令构建复用。
///
/// effort 六档：low/medium/high/xhigh/max（default 或未知值视为未设置）。
pub fn effort_from_options(options: &HashMap<String, serde_json::Value>) -> Option<String> {
    options
        .get("effort")
        .and_then(serde_json::Value::as_str)
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| matches!(value.as_str(), "low" | "medium" | "high" | "xhigh" | "max"))
}

pub fn extra_args_from_options(options: &HashMap<String, serde_json::Value>) -> Vec<String> {
    options
        .get("extraArgs")
        .and_then(serde_json::Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .filter(|value| !value.trim().is_empty())
                .collect()
        })
        .unwrap_or_default()
}

pub fn verbose_from_options(options: &HashMap<String, serde_json::Value>) -> bool {
    options
        .get("verbose")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

pub fn max_turns_from_options(options: &HashMap<String, serde_json::Value>) -> Option<u64> {
    options.get("maxTurns").and_then(serde_json::Value::as_u64)
}

/// Codex `-c model_reasoning_effort=<v>` 的取值：codex 无 max 档，max 映射为 xhigh。
pub fn codex_reasoning_effort(effort: &str) -> Option<&'static str> {
    match effort {
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "xhigh" | "max" => Some("xhigh"),
        _ => None,
    }
}

/// Claude 无 --effort flag，effort 经 `MAX_THINKING_TOKENS` 环境变量注入思考预算。
pub fn claude_max_thinking_tokens(effort: &str) -> Option<u32> {
    match effort {
        "low" => Some(4096),
        "medium" => Some(10000),
        "high" => Some(16000),
        "xhigh" => Some(31999),
        "max" => Some(63999),
        _ => None,
    }
}
