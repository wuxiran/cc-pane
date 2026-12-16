use super::*;

#[test]
fn codex_overrides_become_nested_json() {
    let (json, rejected) = codex_config_overrides_to_json(&[
        "model_provider=\"ccpanes_relay\"".to_string(),
        "model_providers.ccpanes_relay.base_url=\"https://relay.example/v1\"".to_string(),
        "model_providers.ccpanes_relay.env_key=\"CCPANES_CODEX_API_KEY\"".to_string(),
        "model_reasoning_effort=\"high\"".to_string(),
        "model_context_window=400000".to_string(),
        "not valid toml".to_string(),
    ]);
    assert_eq!(json["model_provider"], "ccpanes_relay");
    assert_eq!(
        json["model_providers"]["ccpanes_relay"]["base_url"],
        "https://relay.example/v1"
    );
    assert_eq!(
        json["model_providers"]["ccpanes_relay"]["env_key"],
        "CCPANES_CODEX_API_KEY"
    );
    assert_eq!(json["model_reasoning_effort"], "high");
    assert_eq!(json["model_context_window"], 400000);
    assert_eq!(rejected, vec!["not valid toml".to_string()]);
}

#[test]
fn overlay_debug_never_prints_values() {
    let overlay = AgentChatLaunchOverlay {
        env: vec![("CODEX_API_KEY".into(), "sk-secret-value".into())],
        ..Default::default()
    };
    let printed = format!("{overlay:?}");
    assert!(printed.contains("CODEX_API_KEY"));
    assert!(!printed.contains("sk-secret-value"));
}

#[test]
fn config_values_keep_only_dash_c_pairs() {
    let args = vec![
        "-c".to_string(),
        "a=1".to_string(),
        "--model".to_string(),
        "x".to_string(),
        "-c".to_string(),
        "b=\"2\"".to_string(),
    ];
    assert_eq!(config_values(&args), vec!["a=1", "b=\"2\""]);
}
