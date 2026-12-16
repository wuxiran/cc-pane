use super::*;
use crate::models::provider::ProviderModel;

fn provider(id: &str, provider_type: ProviderType) -> Provider {
    Provider {
        id: id.to_string(),
        name: "Test Provider".to_string(),
        provider_type,
        api_key: Some("sk-secret".to_string()),
        base_url: Some("https://gw.example/v1".to_string()),
        region: None,
        project_id: None,
        aws_profile: None,
        config_dir: None,
        models: vec![ProviderModel {
            id: "model-a".to_string(),
            ..Default::default()
        }],
        default_model_id: None,
        codex_wire_api: None,
        is_default: false,
        ..Provider::default()
    }
}

#[test]
fn secret_never_enters_the_config() {
    // dsh 的 doctrine：配置只带引用，不带密钥。一旦有人图省事把 key 直接
    // 写进配置，那份配置就不再能安全同步/展示。
    let (routes, env) = build_providers(&[provider("acme", ProviderType::OpenAI)]).unwrap();
    let text = serde_json::to_string(&routes).unwrap();
    assert!(!text.contains("sk-secret"), "{text}");
    assert_eq!(routes["acme"]["apiKeyEnv"], "CCPANES_ACME_API_KEY");
    assert_eq!(
        env,
        vec![("CCPANES_ACME_API_KEY".to_string(), "sk-secret".to_string())]
    );
}

#[test]
fn native_auth_providers_produce_no_route() {
    // Bedrock/Vertex 要的是 AWS 凭据 / ADC，不是 apiKey；给它们生成
    // apiKey 路由等于造一个必然失败的配置。
    for kind in [
        ProviderType::Bedrock,
        ProviderType::Vertex,
        ProviderType::ConfigProfile,
    ] {
        assert!(
            map_provider(&provider("x", kind)).is_none(),
            "{kind:?} should not map to a hand-declared route"
        );
    }
}

#[test]
fn system_provider_entry_is_skipped() {
    let p = provider(SYSTEM_PROVIDER_ID, ProviderType::OpenAI);
    assert!(map_provider(&p).is_none());
}

#[test]
fn provider_without_models_is_skipped() {
    // 手工声明的路由必须列全模型，空列表会让每次请求 UNKNOWN_MODEL。
    let mut p = provider("acme", ProviderType::OpenAI);
    p.models.clear();
    assert!(map_provider(&p).is_none());
}

#[test]
fn provider_without_base_url_is_skipped() {
    let mut p = provider("acme", ProviderType::OpenAI);
    p.base_url = None;
    assert!(map_provider(&p).is_none());
}

#[test]
fn anthropic_and_openai_get_different_protocols() {
    let anthropic = map_provider(&provider("a", ProviderType::Anthropic)).unwrap();
    assert_eq!(anthropic.config["api"], "anthropic-messages");
    let openai = map_provider(&provider("o", ProviderType::OpenAI)).unwrap();
    assert_eq!(openai.config["api"], "openai-completions");
}

#[test]
fn route_id_is_lowercased_and_sanitized() {
    let mapped = map_provider(&provider("My Provider!", ProviderType::OpenAI)).unwrap();
    assert_eq!(mapped.route, "my-provider");
    assert_eq!(mapped.config["apiKeyEnv"], "CCPANES_MY_PROVIDER_API_KEY");
}

#[test]
fn special_characters_survive_as_json_values() {
    // 改走 JSON 后不再手写 YAML 转义——serde 负责。这条守住「别退回
    // 手拼字符串」：引号、冒号、中文都必须原样往返。
    let mut p = provider("acme", ProviderType::OpenAI);
    p.name = "Bob's \"Gateway\": 中文".to_string();
    let mapped = map_provider(&p).unwrap();
    assert_eq!(mapped.config["displayName"], "Bob's \"Gateway\": 中文");
}

#[test]
fn no_mappable_provider_yields_nothing() {
    assert!(build_providers(&[]).is_none());
    assert!(build_providers(&[provider("b", ProviderType::Bedrock)]).is_none());
}

#[test]
fn routes_are_keyed_by_route_name() {
    let (routes, _) = build_providers(&[
        provider("alpha", ProviderType::OpenAI),
        provider("beta", ProviderType::Anthropic),
    ])
    .unwrap();
    let obj = routes.as_object().unwrap();
    assert_eq!(obj.len(), 2);
    assert!(obj.contains_key("alpha"));
    assert!(obj.contains_key("beta"));
    assert_eq!(routes["alpha"]["models"][0]["id"], "model-a");
}

#[test]
fn deepseek_official_key_prefers_the_default_provider() {
    let mut first = provider("ds-a", ProviderType::Proxy);
    first.base_url = Some("https://api.deepseek.com/anthropic".into());
    first.api_key = Some("sk-a".into());
    first.models.clear();
    let mut second = provider("ds-b", ProviderType::OpenAI);
    second.base_url = Some("https://API.deepseek.com".into());
    second.api_key = Some("sk-b".into());
    second.is_default = true;
    let other = provider("acme", ProviderType::OpenAI);
    assert_eq!(
        deepseek_official_key(&[first.clone(), other.clone(), second]).as_deref(),
        Some("sk-b")
    );
    assert_eq!(
        deepseek_official_key(&[first, other.clone()]).as_deref(),
        Some("sk-a")
    );
    assert_eq!(deepseek_official_key(&[other]), None);
}

#[test]
fn lookalike_hosts_are_not_deepseek_official() {
    assert!(is_deepseek_official("https://api.deepseek.com"));
    assert!(is_deepseek_official("https://api.deepseek.com:443/v1"));
    assert!(!is_deepseek_official(
        "https://api.deepseek.com.evil.example"
    ));
    assert!(!is_deepseek_official("https://gw.example/api.deepseek.com"));
}
