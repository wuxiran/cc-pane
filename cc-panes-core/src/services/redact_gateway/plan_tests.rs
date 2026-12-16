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
