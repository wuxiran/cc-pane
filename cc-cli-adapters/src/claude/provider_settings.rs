//! 每会话 `--settings` 文件：托管供应商环境 + 原生配置片段

use super::ClaudeAdapter;
use crate::CliAdapterContext;
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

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

impl ClaudeAdapter {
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

    pub(super) fn generate_provider_settings(ctx: &CliAdapterContext) -> Result<Option<String>> {
        // 分层原生配置（中转站片段 ← 运行配置片段，core 已深合并）：作为 settings 打底，
        // 生成的 env 在路由键上胜出。
        let mut settings = ctx
            .adapter_options
            .get(crate::NATIVE_CLAUDE_SETTINGS_OPTION)
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        let env = Self::managed_provider_env(ctx)?;
        // statusLine 拿订阅额度（issue #62）：片段里用户写的 statusLine 改由 hook 转调。
        let statusline = Self::ccpanes_statusline(ctx, &mut settings);
        if env.is_none() && settings.is_empty() && statusline.is_none() {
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
        if let Some(statusline) = statusline {
            statusline.apply(&mut settings);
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
}

#[cfg(test)]
#[path = "provider_settings_tests.rs"]
mod tests;
