use super::*;

#[test]
fn magpie_multi_protocol_relay_splits_by_family_and_keeps_all_endpoints() {
    let raw = r#"{"providers":[{"id":"myrelay","name":"My Relay","key":"sk-x",
            "anthropic":"https://relay.example.com","chat":"https://relay.example.com/v1",
            "models":["claude-sonnet-4-5",{"id":"gpt-5"}],"headers":{"X":"y"}}],"groups":[]}"#;
    let batch = parse_magpie_providers(raw).unwrap();
    assert_eq!(batch.candidates.len(), 2);
    let claude = &batch.candidates[0].provider;
    assert_eq!(claude.provider_type, ProviderType::Anthropic);
    assert_eq!(claude.name, "My Relay (Claude)");
    assert_eq!(claude.api_key.as_deref(), Some("sk-x"));
    assert_eq!(claude.models.len(), 2);
    let codex = &batch.candidates[1].provider;
    assert_eq!(codex.provider_type, ProviderType::OpenAI);
    assert_eq!(codex.codex_wire_api.as_deref(), Some("chat"));
    assert_eq!(
        codex.endpoints.chat.as_deref(),
        Some("https://relay.example.com/v1")
    );
    assert_eq!(
        codex.source.as_ref().and_then(|s| s.external_id.as_deref()),
        Some("myrelay")
    );
    assert_ne!(batch.candidates[0].key, batch.candidates[1].key);
}

#[test]
fn magpie_single_protocol_keeps_plain_name_and_skips_unusable_entries() {
    let raw = "\u{feff}{\"providers\":[{\"id\":\"a\",\"name\":\"A\",\"gemini\":\"https://g\"},{\"id\":\"v\",\"vertex\":{}},{\"key\":\"k\"}]}";
    let batch = parse_magpie_providers(raw).unwrap();
    assert_eq!(batch.candidates.len(), 1);
    assert_eq!(batch.candidates[0].provider.name, "A");
    assert_eq!(
        batch.candidates[0].provider.provider_type,
        ProviderType::Gemini
    );
    assert_eq!(batch.skipped_unsupported, 1);
    assert_eq!(batch.skipped_empty, 1);
}

#[test]
fn magpie_invalid_json_error_does_not_echo_content() {
    let err = parse_magpie_providers("{\"key\":\"sk-secret\"")
        .err()
        .unwrap();
    assert!(!err.to_string().contains("sk-secret"));
}

#[test]
fn same_provider_matches_by_source_id_or_name_and_url() {
    let batch =
        parse_magpie_providers(r#"{"providers":[{"id":"r","name":"R","anthropic":"https://x/"}]}"#)
            .unwrap();
    let candidate = &batch.candidates[0].provider;
    let mut existing = candidate.clone();
    existing.name = "Renamed".into();
    assert!(is_same_provider(&existing, candidate));
    existing.source = None;
    assert!(!is_same_provider(&existing, candidate));
    existing.name = "R".into();
    existing.endpoints.anthropic = Some("https://x".into());
    assert!(is_same_provider(&existing, candidate));
}

#[test]
fn supplement_fills_only_empty_fragments_and_missing_windows() {
    let mut candidate = Provider {
        models: vec![ProviderModel {
            id: "m".into(),
            context_window_tokens: Some(1_000_000),
            ..ProviderModel::default()
        }],
        ..Provider::default()
    };
    candidate
        .native_overrides
        .insert("codex".into(), "disable_response_storage = true".into());
    let mut existing = Provider {
        models: vec![ProviderModel {
            id: "m".into(),
            ..ProviderModel::default()
        }],
        ..Provider::default()
    };
    assert!(supplement_native_fields(&mut existing, &candidate));
    assert_eq!(existing.models[0].context_window_tokens, Some(1_000_000));
    assert_eq!(
        existing.native_overrides.get("codex").map(String::as_str),
        Some("disable_response_storage = true")
    );
    // 第二次：已经不空，不再改
    assert!(!supplement_native_fields(&mut existing, &candidate));

    let mut user_edited = existing.clone();
    user_edited
        .native_overrides
        .insert("codex".into(), "service_tier = \"flex\"".into());
    user_edited.models[0].context_window_tokens = Some(5);
    assert!(!supplement_native_fields(&mut user_edited, &candidate));
    assert_eq!(user_edited.models[0].context_window_tokens, Some(5));
    assert!(user_edited.native_overrides["codex"].contains("flex"));
}
