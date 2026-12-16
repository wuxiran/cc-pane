//! 上下文窗口大小的解析与快照生成。

use super::context::ContextRequest;
use super::UsageStatsService;
#[cfg(test)]
use crate::models::UsageEntry;
use crate::models::{ContextUsageSnapshot, ContextUsageStatus};
use crate::services::cli_sessions::ContextObservation;
use crate::services::ProviderService;

const CONTEXT_USAGE_PARSER_VERSION: &str = "context-v1";

/// 兜底上下文窗口大小。Provider DB 三层 lookup 全 miss 时返回这个值，让状态栏
/// `Ctx:` 段显示有效数字而非 `-%` / WINDOW_UNKNOWN。1M 贴近现代大模型上限
/// （Sonnet-4 / Opus-4.5 都是 1M），避免错把真实 1M 模型显示成「200k 半满」。
/// 仅对 claude 生效；codex 仍走 WINDOW_UNKNOWN 因为 `effective = window - 12_000`
/// 没有真实 window 不能硬编。
pub const DEFAULT_CLAUDE_CONTEXT_TOKENS: u64 = 1_000_000;

/// `provider_window_for_request` 的解析结果。`ProviderModel` 命中 Provider DB
/// 时返回，window_source 标 `"provider-model"`；`DefaultFallback` 表示三层全
/// miss 走兜底常量，window_source 标 `"default-fallback:1m"`（或未来其他值）。
/// 区分这两个来源让诊断/排障仍能看出「用户没配」与「配了命中」的差别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowResolution {
    ProviderModel(u64),
    DefaultFallback(u64),
}

impl WindowResolution {
    fn tokens(self) -> u64 {
        match self {
            WindowResolution::ProviderModel(value) | WindowResolution::DefaultFallback(value) => {
                value
            }
        }
    }

    fn source_label(self) -> &'static str {
        match self {
            WindowResolution::ProviderModel(_) => "provider-model",
            // 与 `DEFAULT_CLAUDE_CONTEXT_TOKENS` 保持一致；常量改值时这里同步。
            WindowResolution::DefaultFallback(value) if value == DEFAULT_CLAUDE_CONTEXT_TOKENS => {
                "default-fallback:1m"
            }
            WindowResolution::DefaultFallback(_) => "default-fallback",
        }
    }
}

#[cfg(test)]
pub(super) fn ready_claude_snapshot(
    resume_id: &str,
    usage: UsageEntry,
    window_tokens: u64,
    model: Option<String>,
    observed_at: i64,
) -> ContextUsageSnapshot {
    let used = usage
        .token_input
        .saturating_add(usage.token_cache_read)
        .saturating_add(usage.token_cache_creation);
    ready_snapshot(
        resume_id,
        used,
        used,
        window_tokens,
        window_tokens,
        model,
        "claude-jsonl",
        "claude-jsonl",
        observed_at,
    )
}

#[cfg(test)]
const CODEX_RESERVED: u64 = 12_000;

#[cfg(test)]
pub(super) fn ready_codex_snapshot(
    resume_id: &str,
    _usage: UsageEntry,
    total_tokens: Option<u64>,
    window_tokens: Option<u64>,
    model: Option<String>,
    observed_at: i64,
) -> ContextUsageSnapshot {
    let Some(window) = window_tokens else {
        return unknown_window_snapshot(
            resume_id,
            total_tokens.unwrap_or(0),
            model,
            "codex-jsonl",
            observed_at,
        );
    };
    let Some(raw_used) = total_tokens else {
        return ContextUsageSnapshot::error("USAGE_INVALID", observed_at);
    };
    let Some(effective_window) = window.checked_sub(CODEX_RESERVED) else {
        return unknown_window_snapshot(resume_id, raw_used, model, "codex-jsonl", observed_at);
    };
    if effective_window == 0 {
        return unknown_window_snapshot(resume_id, raw_used, model, "codex-jsonl", observed_at);
    }
    let effective_used = raw_used.saturating_sub(CODEX_RESERVED);
    ready_snapshot(
        resume_id,
        raw_used,
        effective_used,
        window,
        effective_window,
        model,
        "codex-jsonl",
        "codex-jsonl",
        observed_at,
    )
}

impl UsageStatsService {
    /// Provider 解析结果。`DefaultFallback` 与 `ProviderModel` 区分开以便
    /// `window_source` 字段精确标识走的是 Provider DB 还是兜底常量（前端诊断
    /// 仍能区分「配了 1M」与「啥都没配默认 1M」）。
    fn provider_window_for_request(
        &self,
        request: &ContextRequest,
        observed_model: Option<&str>,
    ) -> Option<WindowResolution> {
        let provider_service = self.provider_service.as_ref()?;
        if let Some(window) = window_from_launch_provider(provider_service, request) {
            return Some(window);
        }

        // A restored launch can have stale or incomplete provider metadata in
        // launch_history. The CLI's observed model is authoritative for the
        // response, so use it to find the configured context window globally.
        if let Some(window) = window_from_observed_model(provider_service, observed_model) {
            return Some(window);
        }

        // 兜底：三层 lookup 全 miss 时给个保守值，让状态栏仍能显示百分比。
        // 没声明兜底值的 CLI 走 WINDOW_UNKNOWN。
        request
            .context
            .policy()
            .default_window
            .map(WindowResolution::DefaultFallback)
    }

    pub(super) fn context_observation_snapshot(
        &self,
        request: &ContextRequest,
        observation: Option<&ContextObservation>,
        observed_at: i64,
    ) -> ContextUsageSnapshot {
        let Some(observation) = observation else {
            let mut snapshot = ContextUsageSnapshot::waiting("WAITING_FIRST_RESPONSE", observed_at);
            snapshot.agent_session_id = Some(request.resume_id.clone());
            return snapshot;
        };
        let policy = request.context.policy();
        let resolved = match observation.window_tokens {
            Some(window) => Some((window, policy.source)),
            None => self
                .provider_window_for_request(request, observation.model.as_deref())
                .map(|resolution| (resolution.tokens(), resolution.source_label())),
        };
        let effective = resolved.and_then(|(window, source)| {
            let effective = window.checked_sub(policy.reserved_tokens)?;
            (effective > 0).then_some((window, effective, source))
        });
        let snapshot = match effective {
            Some((window, effective_window, window_source)) => ready_snapshot(
                &request.resume_id,
                observation.used_tokens,
                observation
                    .used_tokens
                    .saturating_sub(policy.reserved_tokens),
                window,
                effective_window,
                observation.model.clone(),
                policy.source,
                window_source,
                observed_at,
            ),
            None => unknown_window_snapshot(
                &request.resume_id,
                observation.used_tokens,
                observation.model.clone(),
                policy.source,
                observed_at,
            ),
        };
        with_window_diagnostic(snapshot, observation.window_diagnostic.as_deref())
    }
}

/// 启动记录里的供应商与模型（没记就用该 CLI 的默认供应商、供应商的默认模型）配置的窗口。
fn window_from_launch_provider(
    provider_service: &ProviderService,
    request: &ContextRequest,
) -> Option<WindowResolution> {
    let provider_id = request
        .record
        .provider_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let requested_model_id = request
        .record
        .model_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());

    if let Some(provider) = match provider_id {
        Some(provider_id) => provider_service.get_provider(provider_id),
        None => provider_service.get_default_provider_for_cli(&request.cli),
    } {
        let model_id = requested_model_id.map(str::to_owned).or_else(|| {
            provider
                .default_model_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        });
        if let Some(model_id) = model_id {
            if let Some(matched) = provider
                .models
                .into_iter()
                .find(|model| model.id.trim() == model_id)
            {
                // 优先 context_window_tokens（数字形式，已 token 计）；
                // fallback context_size（字符串形式，如 "1m"/"500k"）经 parse_context_size_tokens
                // 反解——与 ccpanel 行为对齐。
                if let Some(window) = matched.context_window_tokens {
                    return Some(WindowResolution::ProviderModel(window));
                }
                if let Some(size) = matched.context_size.as_deref() {
                    let tokens = crate::utils::parse_context_size_tokens(size);
                    if tokens > 0 {
                        return Some(WindowResolution::ProviderModel(tokens));
                    }
                }
            }
        }
    }
    None
}

/// 会话里实际观测到的模型名对应的窗口。
fn window_from_observed_model(
    provider_service: &ProviderService,
    observed_model: Option<&str>,
) -> Option<WindowResolution> {
    if let Some(observed_model) = observed_model.map(str::trim) {
        if !observed_model.is_empty() {
            // 第一层：observed model 自带 `[<size>]` 后缀时（注入 `ANTHROPIC_MODEL`
            // 拼了 `[1m]` 就会这样），直接反解拿 token 数——这与 ccpanel
            // `parse_context_window_from_model` 同源。
            let from_suffix = crate::utils::parse_context_window_from_model(observed_model);
            if from_suffix > 0 {
                return Some(WindowResolution::ProviderModel(from_suffix));
            }
            // 第二层：observed model 名在所有 Provider 的 model.id 里能命中
            // （先看 context_window_tokens，再看 context_size）。
            if let Some(matched) = provider_service
                .list_providers()
                .into_iter()
                .flat_map(|provider| provider.models)
                .find(|model| model.id.trim().eq_ignore_ascii_case(observed_model))
            {
                if let Some(window) = matched.context_window_tokens {
                    return Some(WindowResolution::ProviderModel(window));
                }
                if let Some(size) = matched.context_size.as_deref() {
                    let tokens = crate::utils::parse_context_size_tokens(size);
                    if tokens > 0 {
                        return Some(WindowResolution::ProviderModel(tokens));
                    }
                }
            }
        }
    }
    None
}

fn with_window_diagnostic(
    mut snapshot: ContextUsageSnapshot,
    diagnostic_code: Option<&str>,
) -> ContextUsageSnapshot {
    if let Some(diagnostic_code) = diagnostic_code {
        snapshot.diagnostic_code = Some(diagnostic_code.to_string());
    }
    snapshot
}

fn unknown_window_snapshot(
    resume_id: &str,
    used_tokens: u64,
    model: Option<String>,
    usage_source: &str,
    observed_at: i64,
) -> ContextUsageSnapshot {
    ContextUsageSnapshot {
        status: ContextUsageStatus::Ready,
        used_tokens: Some(used_tokens),
        effective_used_tokens: Some(used_tokens),
        window_tokens: None,
        effective_window_tokens: None,
        used_percentage: None,
        remaining_percentage: None,
        model,
        usage_source: Some(usage_source.to_string()),
        window_source: Some("unknown".to_string()),
        agent_session_id: Some(resume_id.to_string()),
        parser_version: Some(CONTEXT_USAGE_PARSER_VERSION.to_string()),
        observed_at,
        diagnostic_code: Some("WINDOW_UNKNOWN".to_string()),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn ready_snapshot(
    resume_id: &str,
    used: u64,
    effective_used: u64,
    window: u64,
    effective_window: u64,
    model: Option<String>,
    usage_source: &str,
    window_source: &str,
    observed_at: i64,
) -> ContextUsageSnapshot {
    let percent = effective_used
        .checked_mul(100)
        .and_then(|value| value.checked_add(effective_window / 2))
        .map(|value| (value / effective_window).min(100) as u8);
    ContextUsageSnapshot {
        status: ContextUsageStatus::Ready,
        used_tokens: Some(used),
        effective_used_tokens: Some(effective_used),
        window_tokens: Some(window),
        effective_window_tokens: Some(effective_window),
        used_percentage: percent,
        remaining_percentage: percent.map(|value| 100u8.saturating_sub(value)),
        model,
        usage_source: Some(usage_source.to_string()),
        window_source: Some(window_source.to_string()),
        agent_session_id: Some(resume_id.to_string()),
        parser_version: Some(CONTEXT_USAGE_PARSER_VERSION.to_string()),
        observed_at,
        diagnostic_code: None,
    }
}
