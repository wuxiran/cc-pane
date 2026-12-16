use super::*;
use aws_lc_rs::signature::{KeyPair, UnparsedPublicKey, ECDSA_P256_SHA256_FIXED};

fn test_pem() -> (String, Vec<u8>) {
    let rng = SystemRandom::new();
    let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let der = doc.as_ref().to_vec();
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der).unwrap();
    let public = key.public_key().as_ref().to_vec();
    let b64 = STANDARD.encode(&der);
    let mut pem = String::from("-----BEGIN PRIVATE KEY-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(chunk).unwrap());
        pem.push('\n');
    }
    pem.push_str("-----END PRIVATE KEY-----\n");
    (pem, public)
}

#[test]
fn jwt_has_es256_header_claims_and_valid_signature() {
    let (pem, public) = test_pem();
    let signer = JwtSigner::from_pem(&pem, "KEY1234567", "TEAM123456").unwrap();
    let at = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let jwt = signer.sign_at(at).unwrap();
    let parts: Vec<&str> = jwt.split('.').collect();
    assert_eq!(parts.len(), 3);
    let header: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
    assert_eq!(
        header,
        serde_json::json!({"alg": "ES256", "kid": "KEY1234567"})
    );
    let claims: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
    assert_eq!(
        claims,
        serde_json::json!({"iss": "TEAM123456", "iat": 1_700_000_000u64})
    );
    let signature = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
    assert_eq!(signature.len(), 64, "ES256 JOSE signature is r||s");
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &public)
        .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
        .expect("signature verifies");
}

#[test]
fn token_is_cached_until_invalidated() {
    let (pem, _) = test_pem();
    let signer = JwtSigner::from_pem(&pem, "K", "T").unwrap();
    let first = signer.token().unwrap();
    assert_eq!(signer.token().unwrap(), first);
    signer.invalidate();
    assert!(signer.cached.lock().is_none());
}

#[test]
fn rejects_garbage_keys() {
    assert!(JwtSigner::from_pem("", "K", "T").is_err());
    assert!(JwtSigner::from_pem(
        "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----",
        "K",
        "T"
    )
    .is_err());
}

#[test]
fn payload_carries_alert_thread_and_deep_link() {
    let payload = build_payload(&Notification {
        title: "cc-pane · claude".into(),
        body: "做完了".into(),
        session_id: "s-1".into(),
        category: "finished".into(),
        computer_instance_id: Some("inst-9".into()),
        extra: None,
        content_available: false,
    });
    assert_eq!(payload["aps"]["alert"]["title"], "cc-pane · claude");
    assert_eq!(payload["aps"]["alert"]["body"], "做完了");
    assert_eq!(payload["aps"]["thread-id"], "s-1");
    assert_eq!(payload["sessionId"], "s-1");
    assert_eq!(payload["computerInstanceId"], "inst-9");
    assert_eq!(payload["kind"], "finished");

    let without = build_payload(&Notification {
        title: "t".into(),
        body: "b".into(),
        session_id: "s".into(),
        category: "waiting".into(),
        computer_instance_id: None,
        extra: None,
        content_available: false,
    });
    assert!(without.get("computerInstanceId").is_none());
    assert!(without["aps"].get("content-available").is_none());
}

#[test]
fn transfer_payload_has_no_session_and_carries_extra_fields() {
    let mut extra = serde_json::Map::new();
    extra.insert("type".into(), "transfer".into());
    extra.insert("transferId".into(), "t-1".into());
    extra.insert("aps".into(), "ignored".into());
    let payload = build_payload(&Notification {
        title: "mac 发来文件".into(),
        body: "a.pdf · 1.0 KB".into(),
        session_id: String::new(),
        category: "transfer".into(),
        computer_instance_id: Some("inst".into()),
        extra: Some(extra),
        content_available: true,
    });
    assert!(payload.get("sessionId").is_none());
    assert_eq!(payload["aps"]["thread-id"], TRANSFER_THREAD_ID);
    assert_eq!(payload["aps"]["content-available"], 1);
    assert_eq!(payload["aps"]["alert"]["body"], "a.pdf · 1.0 KB");
    assert_eq!(payload["type"], "transfer");
    assert_eq!(payload["transferId"], "t-1");
    assert_eq!(payload["kind"], "transfer");
}

#[test]
fn config_loading_reports_missing_partial_and_env_override() {
    let dir = std::env::temp_dir().join(format!("ccp-apns-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&dir).unwrap();
    let no_env = |_: &str| None;
    assert_eq!(load_config(&dir, no_env), Err(ConfigError::Missing));

    std::fs::write(
        dir.join(CONFIG_FILE),
        r#"{"keyPath":"AuthKey.p8","keyId":"K1","teamId":"T1"}"#,
    )
    .unwrap();
    let config = load_config(&dir, no_env).unwrap();
    assert_eq!(config.key_path, dir.join("AuthKey.p8"));
    assert_eq!(config.bundle_id, None);

    let env = |name: &str| (name == "CCPANES_APNS_KEY_ID").then(|| "K2".to_string());
    assert_eq!(load_config(&dir, env).unwrap().key_id, "K2");

    std::fs::write(dir.join(CONFIG_FILE), r#"{"keyId":"K1"}"#).unwrap();
    assert!(matches!(
        load_config(&dir, no_env),
        Err(ConfigError::Invalid(_))
    ));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn failures_classify_dead_tokens() {
    let (pem, _) = test_pem();
    let signer = JwtSigner::from_pem(&pem, "K", "T").unwrap();
    assert_eq!(
        classify_failure(410, "Unregistered", &signer),
        SendOutcome::TokenInvalid
    );
    assert_eq!(
        classify_failure(400, "BadDeviceToken", &signer),
        SendOutcome::TokenInvalid
    );
    assert!(matches!(
        classify_failure(429, "TooManyRequests", &signer),
        SendOutcome::Failed(_)
    ));
}
