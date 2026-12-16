use super::*;
use crate::models::provider::{ProviderEndpoints, ProviderModel};

fn service() -> (Arc<ProviderService>, ProviderExportService) {
    let dir = std::env::temp_dir().join(format!("ccp-export-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let providers = Arc::new(ProviderService::new(dir.join("providers.json")));
    let export = ProviderExportService::new(providers.clone());
    (providers, export)
}

fn provider(id: &str, provider_type: ProviderType, key: Option<&str>) -> Provider {
    Provider {
        id: id.into(),
        name: format!("{id}-name"),
        provider_type,
        api_key: key.map(str::to_string),
        models: vec![
            ProviderModel {
                id: "model-a".into(),
                label: Some("A".into()),
                ..Default::default()
            },
            ProviderModel {
                id: "model-hidden".into(),
                hidden: true,
                ..Default::default()
            },
        ],
        ..Default::default()
    }
}

fn fixture() -> (Arc<ProviderService>, ProviderExportService) {
    let (providers, export) = service();
    let mut relay = provider("relay", ProviderType::Proxy, Some("sk-relay-secret"));
    relay.endpoints = ProviderEndpoints {
        anthropic: Some("https://relay.example.com/".into()),
        ..Default::default()
    };
    providers.add_provider(relay).unwrap();
    let mut openai = provider("oai", ProviderType::OpenAI, Some("sk-oai-secret"));
    openai.endpoints = ProviderEndpoints {
        chat: Some("https://oai.example.com/v1".into()),
        ..Default::default()
    };
    providers.add_provider(openai).unwrap();
    providers
        .add_provider(provider("nokey", ProviderType::Anthropic, None))
        .unwrap();
    providers
        .add_provider(provider("bed", ProviderType::Bedrock, Some("x")))
        .unwrap();
    (providers, export)
}

#[test]
fn candidates_never_carry_keys_and_flag_unsupported() {
    let (_p, export) = fixture();
    let candidates = export.candidates();
    let json = serde_json::to_string(&candidates).unwrap();
    assert!(!json.contains("sk-relay-secret") && !json.contains("sk-oai-secret"));
    let by_id = |id: &str| candidates.iter().find(|c| c.id == id).unwrap().clone();
    assert_eq!(by_id("relay").protocol, Some(PhoneProtocol::Anthropic));
    assert_eq!(
        by_id("relay").base_url.as_deref(),
        Some("https://relay.example.com")
    );
    assert_eq!(by_id("relay").model_count, 1);
    assert!(by_id("relay").has_key);
    assert_eq!(
        by_id("nokey").unsupported_reason.as_deref(),
        Some("NO_API_KEY")
    );
    assert_eq!(
        by_id("bed").unsupported_reason.as_deref(),
        Some("UNSUPPORTED_TYPE")
    );
}

#[test]
fn redeem_returns_selected_providers_with_keys_once() {
    let (_p, export) = fixture();
    let ticket = export
        .start(vec![
            "relay".into(),
            "oai".into(),
            "nokey".into(),
            "bed".into(),
        ])
        .unwrap();
    assert_eq!(ticket.code.len(), 6);
    assert!(export.status().active);
    let payload = export.redeem(&ticket.code, "device:phone").unwrap();
    assert_eq!(payload.providers.len(), 2);
    let relay = &payload.providers[0];
    assert_eq!(relay.api_key, "sk-relay-secret");
    assert_eq!(relay.protocol, PhoneProtocol::Anthropic);
    assert_eq!(relay.default_model_id.as_deref(), Some("model-a"));
    assert_eq!(relay.models.len(), 1);
    assert_eq!(payload.providers[1].protocol, PhoneProtocol::OpenaiChat);
    assert_eq!(payload.providers[1].base_url, "https://oai.example.com/v1");
    let reasons: Vec<_> = payload.skipped.iter().map(|s| s.reason.as_str()).collect();
    assert_eq!(reasons, ["NO_API_KEY", "UNSUPPORTED_TYPE"]);
    // 单次使用
    assert_eq!(
        export.redeem(&ticket.code, "device:phone").unwrap_err(),
        ExportRejection::Invalid { attempts_left: 0 }
    );
    assert!(!export.status().active);
    // Debug 不泄露密钥
    assert!(!format!("{relay:?}").contains("sk-relay"));
}

#[test]
fn wrong_codes_burn_attempts_then_lock() {
    let (_p, export) = fixture();
    let ticket = export.start(vec!["relay".into()]).unwrap();
    let wrong = if ticket.code == "000000" {
        "111111"
    } else {
        "000000"
    };
    for left in (1..EXPORT_MAX_ATTEMPTS).rev() {
        assert_eq!(
            export.redeem(wrong, "device:x").unwrap_err(),
            ExportRejection::Invalid {
                attempts_left: left
            }
        );
    }
    assert_eq!(
        export.redeem(wrong, "device:x").unwrap_err(),
        ExportRejection::Locked
    );
    // 作废后正确码也不行
    assert!(export.redeem(&ticket.code, "device:x").is_err());
}

#[test]
fn expired_code_is_rejected() {
    let (_p, export) = fixture();
    let start = Utc::now();
    let ticket = export.start_at(vec!["relay".into()], start).unwrap();
    let late = start + Duration::seconds(EXPORT_CODE_TTL_SECS + 1);
    assert_eq!(
        export
            .redeem_at(&ticket.code, "device:x", late)
            .unwrap_err(),
        ExportRejection::Expired
    );
}

#[test]
fn global_failure_window_rate_limits_even_fresh_codes() {
    let (_p, export) = fixture();
    let now = Utc::now();
    for _ in 0..FAILURE_WINDOW_LIMIT {
        let _ = export.redeem_at("123456", "device:x", now);
    }
    let ticket = export.start_at(vec!["relay".into()], now).unwrap();
    assert_eq!(
        export.redeem_at(&ticket.code, "device:x", now).unwrap_err(),
        ExportRejection::RateLimited
    );
    // 窗口过后恢复
    let later = now + Duration::seconds(FAILURE_WINDOW_SECS + 1);
    let fresh = export.start_at(vec!["relay".into()], later).unwrap();
    assert!(export.redeem_at(&fresh.code, "device:x", later).is_ok());
}

#[test]
fn start_validates_selection() {
    let (_p, export) = fixture();
    assert!(export.start(vec![]).is_err());
    assert!(export.start(vec!["missing".into()]).is_err());
    let many = (0..=EXPORT_MAX_PROVIDERS)
        .map(|i| format!("p{i}"))
        .collect();
    assert!(export.start(many).is_err());
}
