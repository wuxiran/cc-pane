//! CC-Panes Provider → dsh `llm-pi-ai` 路由映射
//!
//! dsh 的模型路由由 `llm-pi-ai` 插件承担，配置形状是
//! `llm-pi-ai.providers.<route>`，我们经 **patch 层**改那一行而不是写
//! `settings.yaml`——后者是 dsh 自己的可读写状态文件（存 `ui-onboarding` 等
//! 用户设置），整份覆盖会把用户在 dsh UI 里改的东西抹掉。
//!
//! 两条它自己定死的规矩决定了本模块的写法：
//!
//! 1. **配置只存凭据引用，不存密钥**（`apiKeyEnv: FOO_API_KEY`）。密钥走凭据层，
//!    而进程环境是凭据层里优先级最高的一层。所以我们把 key 走 env 注入，
//!    settings 里只留引用名——用户在 CC-Panes 配一次，所有标签都生效，
//!    不必每开一个新标签在 dsh 自己的 Models 页重填。
//! 2. **手工声明的路由必须自带 `models` 列表**（pi-ai 没有这个 key 的目录），
//!    且「声明了 models 就得列全」。没有模型的 Provider 因此不生成路由——
//!    生成一个空路由只会让请求以 `UNKNOWN_MODEL` 失败，不如不出现。

use crate::models::provider::{Provider, ProviderType, SYSTEM_PROVIDER_ID};

/// 一个 Provider 映射出来的东西：一条路由 + 要注入的 env。
pub(super) struct MappedProvider {
    /// 路由名（`providers` 字典的键）
    pub route: String,
    /// 该路由的配置对象
    pub config: serde_json::Value,
    /// 该路由的凭据 env（名字与 `apiKeyEnv` 一致）
    pub env: Option<(String, String)>,
}

/// dsh 的 route id 约束：小写。用 Provider id 派生，非法字符折成 `-`。
fn route_id(provider: &Provider) -> String {
    let mapped: String = provider
        .id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = mapped.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "ccpanes-provider".to_string()
    } else {
        trimmed
    }
}

/// 该路由的凭据引用名。必须是 POSIX shell 标识符（dsh 的 `credentialRef` 要求）。
fn api_key_env_name(route: &str) -> String {
    let upper: String = route
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("CCPANES_{upper}_API_KEY")
}

/// Provider 类型 → dsh 的 wire protocol。
///
/// 只有明确知道协议的才映射。返回 None 表示这个类型不该走
/// 「手工声明路由」这条路（原生鉴权类：Bedrock 要 AWS 凭据、Vertex 要 ADC、
/// ConfigProfile 根本没有端点），硬塞一个 apiKey 路由只会做出一个必然失败的配置。
fn wire_protocol(provider_type: ProviderType) -> Option<&'static str> {
    match provider_type {
        // Anthropic 系（含反代）走 anthropic-messages
        ProviderType::Anthropic | ProviderType::Proxy => Some("anthropic-messages"),
        // OpenAI 兼容系
        ProviderType::OpenAI | ProviderType::OpenCode | ProviderType::Kimi | ProviderType::Grok => {
            Some("openai-completions")
        }
        // 原生鉴权 / 无端点 / 非 LLM：不生成路由
        ProviderType::Bedrock
        | ProviderType::Vertex
        | ProviderType::ConfigProfile
        | ProviderType::Cursor
        | ProviderType::Gemini
        // 本机网关按目标 CLI 分接口，不是单一协议的路由；这一批不映射。
        | ProviderType::LocalGateway => None,
    }
}

/// 把一个 Provider 映射成 dsh 的路由（JSON 对象）。不适用时返回 None。
pub(super) fn map_provider(provider: &Provider) -> Option<MappedProvider> {
    // 合成的「系统环境变量」条目不落盘也不注入，语义就是「什么都别做」。
    if provider.id == SYSTEM_PROVIDER_ID {
        return None;
    }
    let api = wire_protocol(provider.provider_type)?;
    let base_url = provider.base_url.as_ref()?;
    // 手工声明的路由必须列全模型；一个都没有就不是个能用的路由。
    if provider.models.is_empty() {
        return None;
    }

    let route = route_id(provider);
    let env_name = api_key_env_name(&route);

    let models: Vec<serde_json::Value> = provider
        .models
        .iter()
        .map(|model| {
            let mut entry = serde_json::Map::new();
            entry.insert("id".into(), model.id.as_str().into());
            if let Some(label) = &model.label {
                entry.insert("name".into(), label.as_str().into());
            }
            if let Some(window) = model.context_window_tokens {
                entry.insert("contextWindow".into(), window.into());
            }
            serde_json::Value::Object(entry)
        })
        .collect();

    let mut config = serde_json::Map::new();
    config.insert("displayName".into(), provider.name.as_str().into());
    config.insert("api".into(), api.into());
    config.insert("baseURL".into(), base_url.as_str().into());
    if provider.api_key.is_some() {
        config.insert("apiKeyEnv".into(), env_name.as_str().into());
    }
    config.insert("models".into(), models.into());

    Some(MappedProvider {
        route,
        config: serde_json::Value::Object(config),
        env: provider.api_key.as_ref().map(|key| (env_name, key.clone())),
    })
}

/// 把一组 Provider 映射成 `llm-pi-ai` 的 `providers` 配置 + 要注入的 env。
///
/// 没有任何可映射的 Provider 时返回 None——空 `providers` 会让适配器 dormant
/// 挂载，与不写等价，那就别产生一个空 patch 行。
pub(super) fn build_providers(
    providers: &[Provider],
) -> Option<(serde_json::Value, Vec<(String, String)>)> {
    let mapped: Vec<MappedProvider> = providers.iter().filter_map(map_provider).collect();
    if mapped.is_empty() {
        return None;
    }

    let mut routes = serde_json::Map::new();
    let mut env = Vec::new();
    for item in mapped {
        routes.insert(item.route, item.config);
        if let Some(pair) = item.env {
            env.push(pair);
        }
    }
    Some((serde_json::Value::Object(routes), env))
}

/// dsh 内置 `deepseek-official` 路由读取的凭据引用名（`dsh-llm-deepseek-api-key`
/// 的 `apiKeyEnv` 默认值）。
pub(super) const DEEPSEEK_OFFICIAL_KEY_ENV: &str = "DEEPSEEK_API_KEY";

/// 端点是不是 DeepSeek 官方 API（`api.deepseek.com`，任意路径：OpenAI 兼容根与
/// `/anthropic` 反代形态都算）。
fn is_deepseek_official(base_url: &str) -> bool {
    let rest = base_url
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let host = rest.split(['/', ':', '?', '#']).next().unwrap_or("");
    host.eq_ignore_ascii_case("api.deepseek.com")
}

/// 给 dsh 默认的 `deepseek-official` 路由找一把官方 key。
///
/// CC-Panes 里的 DeepSeek 供应商（预设「DeepSeek」走 Anthropic 反代形态、通常
/// **不带模型列表**）不会被 [`map_provider`] 映射成路由——它本来也不必：dsh 自带
/// `deepseek-official` 路由与完整模型目录，只差一把 `DEEPSEEK_API_KEY`。
/// 多个候选时默认供应商优先，其余保持注册顺序。
pub(super) fn deepseek_official_key(providers: &[Provider]) -> Option<String> {
    let mut candidates: Vec<&Provider> = providers
        .iter()
        .filter(|provider| provider.id != SYSTEM_PROVIDER_ID)
        .filter(|provider| {
            provider
                .base_url
                .as_deref()
                .is_some_and(is_deepseek_official)
        })
        .filter(|provider| {
            provider
                .api_key
                .as_deref()
                .is_some_and(|key| !key.trim().is_empty())
        })
        .collect();
    candidates.sort_by_key(|provider| !provider.is_default);
    candidates
        .first()
        .and_then(|provider| provider.api_key.clone())
}

#[cfg(test)]
#[path = "provider_mapping_tests.rs"]
mod tests;
