use super::*;
use serde_json::json;

fn set(tool: &str, fragment: &str, key: &str, value: Option<Value>) -> String {
    set_native_override_key(tool, fragment, key, value.as_ref()).expect("edit should succeed")
}

#[test]
fn codex_set_preserves_comments_and_other_content() {
    let fragment = "# my tweaks\nmodel_verbosity = \"low\" # keep\n\n[tui]\nnotifications = true\n";
    let next = set("codex", fragment, "service_tier", Some(json!("fast")));
    assert!(next.starts_with("# my tweaks\nmodel_verbosity = \"low\" # keep\n"));
    assert!(next.contains("service_tier = \"fast\""));
    assert!(next.contains("[tui]\nnotifications = true"));
    // 新键是根级键，必须落在第一个表头之前，否则会被当成 [tui] 的子键
    assert!(next.find("service_tier").unwrap() < next.find("[tui]").unwrap());
    let parsed: toml::Table = next.parse().unwrap();
    assert_eq!(parsed["service_tier"].as_str(), Some("fast"));
    assert_eq!(parsed["tui"]["notifications"].as_bool(), Some(true));
}

#[test]
fn codex_overwrite_keeps_inline_comment_and_remove_round_trips() {
    let fragment = "model_reasoning_effort = \"low\" # tuned\nfoo = 1\n";
    let next = set(
        "codex",
        fragment,
        "model_reasoning_effort",
        Some(json!("high")),
    );
    assert_eq!(next, "model_reasoning_effort = \"high\" # tuned\nfoo = 1\n");
    let removed = set("codex", &next, "model_reasoning_effort", None);
    assert_eq!(removed, "foo = 1\n");
}

#[test]
fn codex_numbers_and_empty_fragment() {
    let next = set(
        "codex",
        "",
        "model_auto_compact_token_limit",
        Some(json!(200000)),
    );
    assert_eq!(next.trim(), "model_auto_compact_token_limit = 200000");
    assert_eq!(
        set("codex", &next, "model_auto_compact_token_limit", None),
        ""
    );
}

#[test]
fn removing_a_missing_key_returns_the_original_text() {
    let fragment = "# only a comment\n";
    assert_eq!(set("codex", fragment, "service_tier", None), fragment);
    assert_eq!(set("claude", "{ \"a\": 1 }", "env.X", None), "{ \"a\": 1 }");
}

#[test]
fn invalid_fragment_is_an_error_not_a_clobber() {
    assert!(
        set_native_override_key("codex", "a = ", "service_tier", Some(&json!("fast"))).is_err()
    );
    assert!(set_native_override_key("claude", "{", "model", None).is_err());
}

#[test]
fn forbidden_and_secret_keys_are_rejected() {
    assert!(set_native_override_key("codex", "", "model_provider", Some(&json!("x"))).is_err());
    assert!(set_native_override_key("codex", "", "api_key", Some(&json!("x"))).is_err());
    assert!(set_native_override_key("gemini", "", "a", Some(&json!(1))).is_err());
    assert!(set_native_override_key("codex", "", "a..b", Some(&json!(1))).is_err());
}

#[test]
fn claude_json_set_and_remove_keep_other_keys() {
    let next = set(
        "claude",
        "{ \"env\": { \"FOO\": \"1\" } }",
        "alwaysThinkingEnabled",
        Some(json!(true)),
    );
    let parsed: Value = serde_json::from_str(&next).unwrap();
    assert_eq!(
        parsed,
        json!({ "env": { "FOO": "1" }, "alwaysThinkingEnabled": true })
    );
    let removed = set("claude", &next, "alwaysThinkingEnabled", None);
    let parsed: Value = serde_json::from_str(&removed).unwrap();
    assert_eq!(parsed, json!({ "env": { "FOO": "1" } }));
    assert_eq!(set("claude", "{\"a\":1}", "a", None), "");
}
