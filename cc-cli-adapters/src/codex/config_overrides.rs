//! 每次启动的 `-c` 覆盖：供应商、提示词、TUI（MCP 部分见 `mcp_overrides`）

use super::CodexAdapter;
use std::collections::HashMap;

/// 隐私 → 关遥测（Codex 的 `analytics.enabled`，没有环境变量形式）。
pub const CODEX_ANALYTICS_OFF: &str = "analytics.enabled=false";

const CCPANES_CODEX_API_KEY_ENV: &str = "CCPANES_CODEX_API_KEY";

impl CodexAdapter {
    fn is_simple_toml_key_segment(segment: &str) -> bool {
        !segment.is_empty()
            && segment
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    }

    pub(super) fn format_toml_key_segment_for_cli(segment: &str) -> String {
        if Self::is_simple_toml_key_segment(segment) {
            segment.to_string()
        } else {
            serde_json::to_string(segment).unwrap_or_else(|_| {
                format!("\"{}\"", segment.replace('\\', "\\\\").replace('"', "\\\""))
            })
        }
    }

    pub(super) fn format_toml_string_for_cli(value: &str) -> String {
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

    pub(super) fn push_developer_instructions_override(args: &mut Vec<String>, prompt: &str) {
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

    pub(super) fn push_yolo_mode_arg(args: &mut Vec<String>) {
        args.push("--dangerously-bypass-approvals-and-sandbox".to_string());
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
}

#[cfg(test)]
#[path = "config_overrides_tests.rs"]
mod tests;
