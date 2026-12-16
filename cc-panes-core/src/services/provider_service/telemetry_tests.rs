use super::*;

const ON: LaunchEnvOptions = LaunchEnvOptions {
    disable_telemetry: true,
    redact_gateway: false,
};

#[test]
fn off_switch_injects_nothing() {
    let off = LaunchEnvOptions::default();
    assert!(telemetry_env_for_launch(off, "p1", AccountKind::ApiKey, true, "claude").is_empty());
}

#[test]
fn api_key_account_gets_cli_specific_vars() {
    let claude = telemetry_env_for_launch(ON, "p1", AccountKind::ApiKey, true, "claude");
    assert_eq!(
        claude,
        [("DISABLE_TELEMETRY", "1"), ("DISABLE_ERROR_REPORTING", "1")]
    );
    assert!(!claude
        .iter()
        .any(|(name, _)| *name == "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"));
    assert_eq!(
        telemetry_env_for_launch(ON, "p1", AccountKind::ApiKey, true, "gemini"),
        [("GEMINI_TELEMETRY_ENABLED", "false")]
    );
    assert_eq!(
        telemetry_env_for_launch(ON, "p1", AccountKind::ApiKey, true, "grok"),
        [
            ("GROK_TELEMETRY_ENABLED", "false"),
            ("DISABLE_TELEMETRY", "1"),
            ("DISABLE_ERROR_REPORTING", "1"),
        ]
    );
}

#[test]
fn login_account_and_system_default_are_never_touched() {
    for cli in ["claude", "gemini", "grok", "codex"] {
        assert!(telemetry_env_for_launch(ON, "p1", AccountKind::Login, true, cli).is_empty());
        assert!(
            telemetry_env_for_launch(ON, SYSTEM_PROVIDER_ID, AccountKind::ApiKey, true, cli)
                .is_empty()
        );
    }
}

#[test]
fn clis_without_confirmed_env_mechanism_are_skipped() {
    for cli in ["codex", "opencode", "kimi", "cursor", "pi", "unknown"] {
        assert!(telemetry_env_for_launch(ON, "p1", AccountKind::ApiKey, true, cli).is_empty());
    }
}

#[test]
fn api_key_account_without_a_key_is_left_alone() {
    assert!(telemetry_env_for_launch(ON, "p1", AccountKind::ApiKey, false, "claude").is_empty());
    assert!(!telemetry_opt_out_applies(
        ON,
        "p1",
        AccountKind::ApiKey,
        false
    ));
    assert!(telemetry_opt_out_applies(
        ON,
        "p1",
        AccountKind::ApiKey,
        true
    ));
}

#[test]
fn carries_api_key_checks_account_key_and_key_vars() {
    let none = std::iter::empty();
    assert!(launch_carries_api_key(Some("sk-x"), none));
    assert!(!launch_carries_api_key(Some("  "), std::iter::empty()));
    assert!(!launch_carries_api_key(None, std::iter::empty()));
    assert!(launch_carries_api_key(
        None,
        [("ANTHROPIC_AUTH_TOKEN", "tok")].into_iter()
    ));
    assert!(launch_carries_api_key(
        None,
        [("GEMINI_API_KEY", "k")].into_iter()
    ));
    assert!(!launch_carries_api_key(
        None,
        [("OPENAI_API_KEY", " ")].into_iter()
    ));
    assert!(!launch_carries_api_key(
        None,
        [("HTTPS_PROXY", "http://x")].into_iter()
    ));
}

#[test]
fn options_follow_privacy_settings() {
    let privacy = PrivacySettings {
        disable_telemetry: true,
        ..PrivacySettings::default()
    };
    assert_eq!(LaunchEnvOptions::from_privacy(&privacy), ON);
    assert_eq!(
        LaunchEnvOptions::from_privacy(&PrivacySettings::default()),
        LaunchEnvOptions::default()
    );
}
