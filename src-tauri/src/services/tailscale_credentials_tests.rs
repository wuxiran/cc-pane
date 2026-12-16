use super::*;

fn output(success: bool, timed_out: bool, text: &str) -> RunOutput {
    RunOutput {
        success,
        timed_out,
        text: text.to_string(),
    }
}

#[test]
fn interactive_login_hands_back_the_browser_link() {
    let waiting = output(
        false,
        true,
        "\nTo authenticate, visit:\n\n\thttps://login.tailscale.com/a/1a2b3c4d5e\n\n",
    );
    assert_eq!(
        classify_interactive_login(&waiting),
        Ok(TailscaleLoginStatus {
            connected: false,
            auth_url: Some("https://login.tailscale.com/a/1a2b3c4d5e".to_string()),
        })
    );
    let headscale = output(false, true, "visit: https://hs.example.com/register/xyz.");
    assert_eq!(
        classify_interactive_login(&headscale)
            .expect("link")
            .auth_url
            .as_deref(),
        Some("https://hs.example.com/register/xyz")
    );
    assert_eq!(
        classify_interactive_login(&output(true, false, "Success.")),
        Ok(CONNECTED)
    );
}

#[test]
fn interactive_login_without_a_link_is_a_failure() {
    assert_eq!(
        classify_interactive_login(&output(false, true, "")),
        Err(TailscaleServeError::Failed {
            detail: "tailscale up timed out".to_string()
        })
    );
    assert!(matches!(
        classify_interactive_login(&output(
            false,
            false,
            "Access denied: checkprefs access denied\nUse 'sudo tailscale up' or 'tailscale set --operator=$USER'"
        )),
        Err(TailscaleServeError::PermissionDenied { .. })
    ));
}

#[test]
fn key_login_failure_never_echoes_the_key() {
    let key = "tskey-auth-kABC123CNTRL-secretsecretsecret";
    let failed = output(
        false,
        false,
        &format!("backend error: invalid key: {key} not valid"),
    );
    let Err(TailscaleServeError::Failed { detail }) = classify_key_login(&failed, key) else {
        panic!("expected failure");
    };
    assert!(!detail.contains(key));
    assert!(detail.contains("invalid key"));
    assert_eq!(
        classify_key_login(&output(true, false, ""), key),
        Ok(CONNECTED)
    );
}

#[test]
fn each_slot_only_accepts_its_own_key_type() {
    let service = TailscaleCredentialService::with_store(ProviderSecretStore::memory());
    assert_eq!(
        service.save(TailscaleCredentialKind::AuthKey, "tskey-api-kABC-secret"),
        Err(TailscaleServeError::InvalidCredential)
    );
    assert_eq!(
        service.save(TailscaleCredentialKind::ApiToken, "tskey-auth-kABC-secret"),
        Err(TailscaleServeError::InvalidCredential)
    );
    for bad in [
        "",
        "tskey-auth-",
        "hunter2",
        "tskey-auth-abc def",
        "tskey-auth-a\nb",
    ] {
        assert_eq!(
            service.save(TailscaleCredentialKind::AuthKey, bad),
            Err(TailscaleServeError::InvalidCredential),
            "{bad:?}"
        );
    }
    assert_eq!(
        service.save(
            TailscaleCredentialKind::AuthKey,
            "  tskey-auth-kABC-secret\n"
        ),
        Ok(())
    );
    assert_eq!(
        service.save(TailscaleCredentialKind::AuthKey, "tskey-client-kABC-secret"),
        Ok(())
    );
}

#[test]
fn saved_keys_are_reported_but_never_returned_in_status() {
    let service = TailscaleCredentialService::with_store(ProviderSecretStore::memory());
    assert_eq!(
        service.status(),
        TailscaleCredentialStatus {
            keychain_available: true,
            auth_key_saved: false,
            api_token_saved: false,
        }
    );
    assert_eq!(
        service.require(TailscaleCredentialKind::ApiToken),
        Err(TailscaleServeError::CredentialMissing)
    );
    service
        .save(TailscaleCredentialKind::ApiToken, "tskey-api-kABC-secret")
        .expect("save");
    assert!(service.status().api_token_saved);
    assert!(!service.status().auth_key_saved);
    assert_eq!(
        service
            .require(TailscaleCredentialKind::ApiToken)
            .as_deref(),
        Ok("tskey-api-kABC-secret")
    );
    service
        .clear(TailscaleCredentialKind::ApiToken)
        .expect("clear");
    assert!(!service.status().api_token_saved);
}

#[test]
fn without_a_keychain_nothing_is_saved() {
    let service = TailscaleCredentialService::with_store(ProviderSecretStore::unavailable());
    assert!(!service.status().keychain_available);
    assert_eq!(
        service.save(TailscaleCredentialKind::AuthKey, "tskey-auth-kABC-secret"),
        Err(TailscaleServeError::KeychainUnavailable)
    );
    assert_eq!(
        service.require(TailscaleCredentialKind::AuthKey),
        Err(TailscaleServeError::KeychainUnavailable)
    );
}
