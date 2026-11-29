//! 这次启动走不走脱敏网关、上游是谁、改写哪个变量（docs/117 §6）。
//!
//! 纯函数：启动路径（真密钥）、注入预览（打码值）、app 侧 daemon 能力预检三处共用，
//! 判定口径只有这一份。

use crate::models::provider::{AccountKind, ProviderType};
use crate::services::provider_service::{ProviderEnvLayer, ProviderLaunchEnv, ResolvedEnvVar};

/// Claude 不填地址时 CLI 用的官方地址。
pub const ANTHROPIC_DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
/// Codex 不填地址时 CLI 用的官方地址。
pub const OPENAI_DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
/// 预览里网关地址的占位（端口与路由 token 启动时才生成）。
pub const PREVIEW_GATEWAY_URL: &str = "http://127.0.0.1:<port>/<route>";

/// 这次启动该怎么接网关。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayRoutePlan {
    /// 原上游 base URL（网关按 token 找到它，路径与 query 原样拼接）。
    pub upstream: String,
    /// 要改写成网关地址的环境变量（不存在时补一条自动生成的）。
    pub base_url_var: Option<&'static str>,
}

fn var_value<'a>(env: &'a ProviderLaunchEnv, name: &str) -> Option<&'a str> {
    env.vars
        .iter()
        .find(|var| var.name == name)
        .map(|var| var.value.trim())
        .filter(|value| !value.is_empty())
}

fn has_any_var(env: &ProviderLaunchEnv, names: &[&str]) -> bool {
    names.iter().any(|name| var_value(env, name).is_some())
}

/// 判定：开关已开的前提下，这次启动是否应当经网关。
///
/// 只认本机会话、Claude / Codex、API key 账号，且这次确实带着一把 key——
/// 登录账号（订阅）以及「API key 账号但没有 key、实际落回 CLI 自己的登录」都不走。
pub fn plan_gateway_route(
    provider_type: ProviderType,
    cli_tool: &str,
    local_runtime: bool,
    env: &ProviderLaunchEnv,
) -> Option<GatewayRoutePlan> {
    if !local_runtime || env.account_kind != Some(AccountKind::ApiKey) {
        return None;
    }
    let has_api_key = env
        .api_key
        .as_deref()
        .is_some_and(|key| !key.trim().is_empty());
    match cli_tool {
        "claude" => {
            if !matches!(
                provider_type,
                ProviderType::Anthropic | ProviderType::Proxy | ProviderType::LocalGateway
            ) || !has_any_var(env, &["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"])
            {
                return None;
            }
            let upstream = var_value(env, "ANTHROPIC_BASE_URL")
                .or(env.base_url.as_deref())
                .unwrap_or(ANTHROPIC_DEFAULT_BASE_URL);
            Some(GatewayRoutePlan {
                upstream: upstream.trim().to_string(),
                base_url_var: Some("ANTHROPIC_BASE_URL"),
            })
        }
        "codex" => {
            if !matches!(
                provider_type,
                ProviderType::OpenAI | ProviderType::LocalGateway
            ) || !(has_api_key || has_any_var(env, &["CODEX_API_KEY", "OPENAI_API_KEY"]))
            {
                return None;
            }
            // OpenAI 类型：适配器把 base_url 写进 `model_providers.<id>.base_url`，那才是生效的地址。
            // 本机网关类型：适配器不声明 model_provider，靠 `OPENAI_BASE_URL` 环境变量。
            let (upstream, var) = if provider_type == ProviderType::LocalGateway {
                (
                    var_value(env, "OPENAI_BASE_URL").or(env.base_url.as_deref()),
                    Some("OPENAI_BASE_URL"),
                )
            } else {
                let var = var_value(env, "OPENAI_BASE_URL").map(|_| "OPENAI_BASE_URL");
                (env.base_url.as_deref(), var)
            };
            Some(GatewayRoutePlan {
                upstream: upstream
                    .unwrap_or(OPENAI_DEFAULT_BASE_URL)
                    .trim()
                    .to_string(),
                base_url_var: var,
            })
        }
        _ => None,
    }
}

/// 把启动环境里的上游地址换成网关地址。
pub fn apply_gateway_base_url(
    env: &mut ProviderLaunchEnv,
    plan: &GatewayRoutePlan,
    gateway_url: &str,
) {
    env.base_url = Some(gateway_url.to_string());
    let Some(name) = plan.base_url_var else {
        return;
    };
    match env.vars.iter_mut().find(|var| var.name == name) {
        Some(var) => var.value = gateway_url.to_string(),
        None => env.vars.push(ResolvedEnvVar {
            name: name.to_string(),
            value: gateway_url.to_string(),
            sensitive: false,
            layer: ProviderEnvLayer::Generated,
            overrides: None,
        }),
    }
}

/// 给子进程的 `NO_PROXY` 补上本机地址：CLI 连网关不能绕去代理。
pub fn no_proxy_with_loopback(existing: Option<&str>) -> String {
    let mut parts: Vec<String> = existing
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect();
    for host in ["127.0.0.1", "localhost"] {
        if !parts.iter().any(|part| part.eq_ignore_ascii_case(host)) {
            parts.push(host.to_string());
        }
    }
    parts.join(",")
}

/// 网关出站用的代理：与 CLI 本来会用的那个一致（启动环境优先，其次宿主进程环境）。
pub fn upstream_proxy(
    upstream: &str,
    launch_env: &std::collections::HashMap<String, String>,
) -> (Option<String>, Option<String>) {
    let lookup = |names: &[&str]| {
        names.iter().find_map(|name| {
            launch_env
                .get(*name)
                .cloned()
                .or_else(|| std::env::var(name).ok())
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
    };
    let proxy = if upstream.starts_with("http://") {
        lookup(&["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"])
    } else {
        lookup(&["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"])
    };
    let no_proxy = lookup(&["NO_PROXY", "no_proxy"]);
    (proxy, no_proxy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(kind: AccountKind, vars: &[(&str, &str)], base_url: Option<&str>) -> ProviderLaunchEnv {
        ProviderLaunchEnv {
            account_kind: Some(kind),
            vars: vars
                .iter()
                .map(|(name, value)| ResolvedEnvVar {
                    name: name.to_string(),
                    value: value.to_string(),
                    sensitive: false,
                    layer: ProviderEnvLayer::Generated,
                    overrides: None,
                })
                .collect(),
            base_url: base_url.map(str::to_string),
            ..ProviderLaunchEnv::default()
        }
    }

    #[test]
    fn claude_api_key_accounts_route_through_their_upstream() {
        let launch = env(
            AccountKind::ApiKey,
            &[
                ("ANTHROPIC_API_KEY", "k"),
                ("ANTHROPIC_BASE_URL", "https://relay.test/api"),
            ],
            Some("https://relay.test/api"),
        );
        let plan = plan_gateway_route(ProviderType::Proxy, "claude", true, &launch).unwrap();
        assert_eq!(plan.upstream, "https://relay.test/api");

        let official = env(AccountKind::ApiKey, &[("ANTHROPIC_API_KEY", "k")], None);
        let plan = plan_gateway_route(ProviderType::Anthropic, "claude", true, &official).unwrap();
        assert_eq!(plan.upstream, ANTHROPIC_DEFAULT_BASE_URL);
        let mut rewritten = official.clone();
        apply_gateway_base_url(&mut rewritten, &plan, "http://127.0.0.1:1/t");
        assert_eq!(
            rewritten
                .env_map()
                .get("ANTHROPIC_BASE_URL")
                .map(String::as_str),
            Some("http://127.0.0.1:1/t")
        );
    }

    #[test]
    fn login_accounts_keyless_accounts_and_remote_runtimes_never_route() {
        let login = env(AccountKind::Login, &[("CLAUDE_CONFIG_DIR", "/x")], None);
        assert!(plan_gateway_route(ProviderType::Anthropic, "claude", true, &login).is_none());
        // API key 账号但没有 key：CLI 会落回自己的（订阅）登录，不能接。
        let keyless = env(
            AccountKind::ApiKey,
            &[("ANTHROPIC_BASE_URL", "https://r")],
            None,
        );
        assert!(plan_gateway_route(ProviderType::Proxy, "claude", true, &keyless).is_none());
        let keyed = env(AccountKind::ApiKey, &[("ANTHROPIC_API_KEY", "k")], None);
        assert!(plan_gateway_route(ProviderType::Anthropic, "claude", false, &keyed).is_none());
        assert!(plan_gateway_route(ProviderType::Bedrock, "claude", true, &keyed).is_none());
        assert!(plan_gateway_route(ProviderType::Anthropic, "gemini", true, &keyed).is_none());
        let mut no_kind = keyed.clone();
        no_kind.account_kind = None;
        assert!(plan_gateway_route(ProviderType::Anthropic, "claude", true, &no_kind).is_none());
    }

    #[test]
    fn codex_uses_provider_base_url_or_env_for_local_gateway() {
        let mut openai = env(
            AccountKind::ApiKey,
            &[
                ("CODEX_API_KEY", "k"),
                ("OPENAI_BASE_URL", "https://o.test/v1"),
            ],
            Some("https://o.test/v1"),
        );
        openai.api_key = Some("k".into());
        let plan = plan_gateway_route(ProviderType::OpenAI, "codex", true, &openai).unwrap();
        assert_eq!(plan.upstream, "https://o.test/v1");
        assert_eq!(plan.base_url_var, Some("OPENAI_BASE_URL"));

        let gateway = env(
            AccountKind::ApiKey,
            &[
                ("CODEX_API_KEY", "k"),
                ("OPENAI_BASE_URL", "http://127.0.0.1:8080/v1"),
            ],
            Some("http://127.0.0.1:8080/v1"),
        );
        let plan = plan_gateway_route(ProviderType::LocalGateway, "codex", true, &gateway).unwrap();
        assert_eq!(plan.upstream, "http://127.0.0.1:8080/v1");

        let keyless = env(AccountKind::ApiKey, &[], None);
        assert!(plan_gateway_route(ProviderType::OpenAI, "codex", true, &keyless).is_none());
    }

    #[test]
    fn no_proxy_gains_loopback_once() {
        assert_eq!(no_proxy_with_loopback(None), "127.0.0.1,localhost");
        assert_eq!(
            no_proxy_with_loopback(Some("corp.local, localhost")),
            "corp.local,localhost,127.0.0.1"
        );
    }
}
