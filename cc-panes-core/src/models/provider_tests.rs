use super::{Provider, ProviderType};
use serde_json::json;

/// 已移除的 Provider 类型（如 glm）反序列化时必须回退默认值，
/// 不能让老 Provider 配置整条加载失败。
#[test]
fn deserialization_falls_back_to_anthropic_for_removed_types() {
    assert_eq!(
        serde_json::from_str::<ProviderType>("\"glm\"").ok(),
        Some(ProviderType::Anthropic)
    );
}

#[test]
fn provider_models_round_trip_and_preserve_default() {
    let input = json!({
        "id": "provider-1",
        "name": "Provider 1",
        "providerType": "open_ai",
        "models": [
            { "id": "gpt-5.4", "label": "GPT 5.4", "defaultEffort": "high", "contextWindowTokens": 353000 },
            { "id": "gpt-5.4-mini", "label": "GPT 5.4 Mini" }
        ],
        "defaultModelId": "gpt-5.4-mini",
        "isDefault": false
    });
    let provider: Provider =
        serde_json::from_value(input.clone()).expect("provider model catalog should deserialize");

    let value = serde_json::to_value(provider).expect("provider should serialize");

    assert_eq!(value, input);
}

#[test]
fn provider_model_hidden_defaults_false_and_is_skipped_when_false() {
    let model: super::ProviderModel =
        serde_json::from_value(json!({ "id": "m" })).expect("legacy model");
    assert!(!model.hidden);
    assert!(serde_json::to_value(&model)
        .unwrap()
        .get("hidden")
        .is_none());

    let hidden: super::ProviderModel =
        serde_json::from_value(json!({ "id": "m", "hidden": true })).expect("hidden model");
    assert!(hidden.hidden);
    assert_eq!(
        serde_json::to_value(&hidden).unwrap()["hidden"],
        json!(true)
    );
}

#[test]
fn legacy_provider_without_model_fields_uses_empty_catalog() {
    let provider: Provider = serde_json::from_value(json!({
        "id": "legacy-provider",
        "name": "Legacy Provider",
        "providerType": "anthropic",
        "isDefault": false
    }))
    .expect("legacy provider should deserialize");

    assert!(provider.models.is_empty());
    assert!(provider.default_model_id.is_none());
}

#[test]
fn provider_model_context_window_rejects_invalid_json_number_types() {
    for invalid_window in [json!(-1), json!(1_000.5), json!("1000")] {
        let result = serde_json::from_value::<Provider>(json!({
            "id": "provider-invalid-window",
            "name": "Provider Invalid Window",
            "providerType": "anthropic",
            "models": [{
                "id": "model-a",
                "contextWindowTokens": invalid_window
            }],
            "isDefault": false
        }));

        assert!(result.is_err());
    }

    let provider: Provider = serde_json::from_value(json!({
        "id": "provider-null-window",
        "name": "Provider Null Window",
        "providerType": "anthropic",
        "models": [{
            "id": "model-a",
            "contextWindowTokens": null
        }],
        "isDefault": false
    }))
    .expect("null context window should mean unknown");

    assert!(provider.models[0].context_window_tokens.is_none());
}

#[test]
fn open_ai_uses_canonical_name_and_accepts_legacy_name() {
    assert_eq!(
        serde_json::from_str::<ProviderType>(r#""open_ai""#).unwrap(),
        ProviderType::OpenAI
    );
    assert_eq!(
        serde_json::from_str::<ProviderType>(r#""open_a_i""#).unwrap(),
        ProviderType::OpenAI
    );
    assert_eq!(
        serde_json::to_string(&ProviderType::OpenAI).unwrap(),
        r#""open_ai""#
    );
}
