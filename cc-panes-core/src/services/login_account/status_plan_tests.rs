use super::*;

struct NoKeychain;
impl KeychainProbe for NoKeychain {
    fn item_exists(&self, _service: &str, _account: Option<&str>) -> Option<bool> {
        Some(false)
    }
}

fn jwt(claims: serde_json::Value) -> String {
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    format!(
        "{}.{}.sig",
        engine.encode(br#"{"alg":"none"}"#),
        engine.encode(claims.to_string())
    )
}

fn claude_layout() -> &'static LoginCliLayout {
    super::super::layout_for("claude").unwrap()
}

#[test]
fn claude_plan_prefers_subscription_type_and_never_returns_tokens() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("acct");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(".claude.json"),
        r#"{"oauthAccount":{"emailAddress":"a@b.co","billingType":"stripe_subscription"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join(".credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"sk-ant-secret","refreshToken":"rt-secret","subscriptionType":"team"}}"#,
    )
    .unwrap();
    let status = login_status(claude_layout(), Some(&dir), &dir, temp.path(), &NoKeychain);
    assert_eq!(status.state, LoginState::LoggedIn);
    assert_eq!(status.plan.as_deref(), Some("Claude Team"));
    assert_eq!(status.auth_kind.as_deref(), Some("oauth"));
    let json = serde_json::to_string(&status).unwrap();
    assert!(!json.contains("secret"));
}

#[test]
fn claude_plan_falls_back_to_title_cased_billing_type() {
    assert_eq!(
        claude_plan_label(None, Some("stripe_subscription")).as_deref(),
        Some("Stripe Subscription")
    );
    assert_eq!(
        claude_plan_label(Some("max"), None).as_deref(),
        Some("Claude Max")
    );
    assert_eq!(
        claude_plan_label(Some("some_new_tier"), None).as_deref(),
        Some("Claude Some New Tier")
    );
    assert_eq!(claude_plan_label(None, None), None);
}

fn codex_status_for(auth_json: &str) -> LoginAccountStatus {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("auth.json"), auth_json).unwrap();
    codex_status(temp.path(), &NoKeychain)
}

#[test]
fn codex_api_key_only_file_reports_api_key_without_leaking_it() {
    let status = codex_status_for(r#"{"OPENAI_API_KEY":"sk-live-secret"}"#);
    assert_eq!(status.plan.as_deref(), Some("API Key"));
    assert_eq!(status.auth_kind.as_deref(), Some("api_key"));
    assert!(!serde_json::to_string(&status).unwrap().contains("sk-live"));

    let empty = codex_status_for(r#"{"OPENAI_API_KEY":""}"#);
    assert_eq!(empty.plan, None);
    let null = codex_status_for(r#"{"OPENAI_API_KEY":null}"#);
    assert_eq!(null.plan, None);
}

#[test]
fn codex_id_token_reports_chatgpt_plan_claim() {
    let token = jwt(serde_json::json!({
        "email": "c@d.co",
        "https://api.openai.com/auth": {"chatgpt_plan_type": "plus"}
    }));
    let auth = format!(r#"{{"tokens":{{"id_token":"{token}","access_token":"at-secret"}}}}"#);
    let status = codex_status_for(&auth);
    assert_eq!(status.plan.as_deref(), Some("ChatGPT Plus"));
    assert_eq!(status.auth_kind.as_deref(), Some("chatgpt"));
    assert_eq!(status.identity.as_deref(), Some("c@d.co"));
    assert!(!serde_json::to_string(&status)
        .unwrap()
        .contains("at-secret"));
}

#[test]
fn codex_auth_mode_wins() {
    let token = jwt(serde_json::json!({"chatgpt_plan_type": "pro"}));
    let auth = format!(
        r#"{{"auth_mode":"chatgpt","OPENAI_API_KEY":"sk-x","tokens":{{"id_token":"{token}"}}}}"#
    );
    assert_eq!(codex_status_for(&auth).plan.as_deref(), Some("ChatGPT Pro"));
    let api = codex_status_for(r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-x"}"#);
    assert_eq!(api.plan.as_deref(), Some("API Key"));
    assert_eq!(api.auth_kind.as_deref(), Some("api_key"));
}
