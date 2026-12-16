use super::*;
use rusqlite::params;
use serde_json::json;

#[test]
fn maps_claude_env_auth_token_and_base_url() {
    let row = map_cc_switch_row(
        "claude",
        "  Relay  ",
        &json!({
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "sk-ant-copy",
                "ANTHROPIC_BASE_URL": "https://api.example.com",
                "ANTHROPIC_MODEL": "claude-sonnet-4-5"
            }
        }),
    )
    .unwrap();
    assert_eq!(row.name, "Relay");
    assert_eq!(row.provider_type, ProviderType::Anthropic);
    assert_eq!(row.api_key.as_deref(), Some("sk-ant-copy"));
    assert_eq!(row.base_url.as_deref(), Some("https://api.example.com"));
    assert_eq!(row.default_model_id.as_deref(), Some("claude-sonnet-4-5"));
}

#[test]
fn maps_codex_auth_and_toml_base_url() {
    let row = map_cc_switch_row(
        "codex",
        "Codex Relay",
        &json!({
            "auth": { "OPENAI_API_KEY": "sk-codex" },
            "config": "model = \"gpt-5\"\n[model_providers.relay]\nbase_url = \"https://codex.example.com/v1\"\n"
        }),
    )
    .unwrap();
    assert_eq!(row.provider_type, ProviderType::OpenAI);
    assert_eq!(row.api_key.as_deref(), Some("sk-codex"));
    assert_eq!(row.default_model_id.as_deref(), Some("gpt-5"));
    assert_eq!(
        row.base_url.as_deref(),
        Some("https://codex.example.com/v1")
    );
}

#[test]
fn maps_gemini_and_opencode_env() {
    let gemini = map_cc_switch_row(
        "gemini",
        "Gemini",
        &json!({ "env": { "GEMINI_API_KEY": "gem-key" } }),
    )
    .unwrap();
    assert_eq!(gemini.provider_type, ProviderType::Gemini);
    assert_eq!(gemini.api_key.as_deref(), Some("gem-key"));

    let opencode = map_cc_switch_row(
        "opencode",
        "OC",
        &json!({
            "env": {
                "OPENAI_API_KEY": "oc-key",
                "OPENAI_BASE_URL": "https://openrouter.ai/api/v1"
            }
        }),
    )
    .unwrap();
    assert_eq!(opencode.provider_type, ProviderType::OpenCode);
    assert_eq!(opencode.api_key.as_deref(), Some("oc-key"));
}

#[test]
fn codex_uses_selected_table_and_preserves_model_and_wire_api() {
    let settings = json!({
        "auth": {"OPENAI_API_KEY": "test-key"},
        "config": "model_provider = 'selected'\nmodel = 'test-model'\n[model_providers.other]\nbase_url = 'https://wrong.example'\n[model_providers.selected]\nbase_url = 'https://selected.example/v1' # comment\nwire_api = 'responses'\n"
    });
    let row = map_cc_switch_row("codex", "Selected", &settings).unwrap();
    assert_eq!(row.base_url.as_deref(), Some("https://selected.example/v1"));
    assert_eq!(row.default_model_id.as_deref(), Some("test-model"));
    assert_eq!(
        candidate_to_provider(&row).codex_wire_api.as_deref(),
        Some("responses")
    );
}

const FULL_CODEX_CONFIG: &str = r#"
model_provider = "relay"
model = "gpt-5.5"
model_catalog_json = "/tmp/catalog.json"
model_context_window = 1000000
model_auto_compact_token_limit = 900000
approval_policy = "never"
sandbox_mode = "danger-full-access"
model_reasoning_effort = "xhigh"
plan_mode_reasoning_effort = "high"
disable_response_storage = true
service_tier = "fast"
notify = ["say"]

[model_providers.relay]
name = "relay"
base_url = "https://relay.example/v1"
wire_api = "responses"
requires_openai_auth = true

[projects."/tmp/x"]
trust_level = "trusted"

[mcp_servers.foo]
command = "foo"

[hooks]
x = 1

[tui]
animations = false
"#;

#[test]
fn splits_full_codex_config_into_layers() {
    let table = FULL_CODEX_CONFIG.parse::<toml::Table>().unwrap();
    let split = split_codex_config(&table);
    assert_eq!(
        split.provider_fragment.keys().collect::<Vec<_>>(),
        vec!["disable_response_storage", "model_catalog_json"]
    );
    assert_eq!(
        split.profile_fragment.keys().collect::<Vec<_>>(),
        vec![
            "model_auto_compact_token_limit",
            "model_reasoning_effort",
            "plan_mode_reasoning_effort",
            "service_tier"
        ]
    );
    assert_eq!(split.context_window_tokens, Some(1_000_000));
    assert!(split.yolo_mode);
    assert_eq!(split.model.as_deref(), Some("gpt-5.5"));
    let mut dropped = split.dropped_keys.clone();
    dropped.sort();
    assert_eq!(
        dropped,
        vec![
            "hooks",
            "mcp_servers",
            "model_provider",
            "notify",
            "projects",
            "tui"
        ]
    );
}

#[test]
fn non_yolo_approval_and_sandbox_go_to_profile_fragment() {
    let table = "approval_policy = \"never\"\nsandbox_mode = \"workspace-write\"\n"
        .parse::<toml::Table>()
        .unwrap();
    let split = split_codex_config(&table);
    assert!(!split.yolo_mode);
    assert_eq!(split.profile_fragment.len(), 2);
    let table = "approval_policy = \"on-request\"\n"
        .parse::<toml::Table>()
        .unwrap();
    assert_eq!(split_codex_config(&table).profile_fragment.len(), 1);
}

#[test]
fn codex_candidate_carries_layers_without_secrets() {
    let settings = json!({
        "auth": {"OPENAI_API_KEY": "sk-secret-value"},
        "config": FULL_CODEX_CONFIG,
    });
    let row = map_cc_switch_row("codex", "Relay", &settings).unwrap();
    assert_eq!(row.context_window_tokens, Some(1_000_000));
    let provider_fragment = row.provider_native_override.clone().unwrap();
    assert!(provider_fragment.contains("disable_response_storage = true"));
    let profile_fragment = row.profile.native_override.clone().unwrap();
    assert!(profile_fragment.contains("service_tier = \"fast\""));
    assert!(row.profile.yolo_mode);
    assert_eq!(row.profile.model_id.as_deref(), Some("gpt-5.5"));
    assert_eq!(row.profile.native_tool.as_deref(), Some("codex"));
    for text in [&provider_fragment, &profile_fragment] {
        assert!(!text.contains("sk-secret-value"));
        assert!(crate::services::native_config::validate_fragment("codex", text).is_empty());
    }
    let provider = candidate_to_provider(&row);
    assert_eq!(provider.models[0].context_window_tokens, Some(1_000_000));
    assert_eq!(
        provider.native_overrides.get("codex"),
        Some(&provider_fragment)
    );
}

#[test]
fn claude_candidate_moves_non_env_keys_to_profile_fragment() {
    let row = map_cc_switch_row(
        "claude",
        "Relay",
        &json!({
            "env": {"ANTHROPIC_AUTH_TOKEN": "sk-x", "ANTHROPIC_BASE_URL": "https://a"},
            "model": "opus",
            "effortLevel": "high",
            "permissions": {"allow": ["Bash"]},
            "apiToken": "leak",
        }),
    )
    .unwrap();
    let fragment = row.profile.native_override.clone().unwrap();
    let parsed: Value = serde_json::from_str(&fragment).unwrap();
    assert_eq!(parsed["effortLevel"], json!("high"));
    assert_eq!(parsed["permissions"]["allow"], json!(["Bash"]));
    assert!(parsed.get("env").is_none());
    assert!(parsed.get("apiToken").is_none());
    assert_eq!(row.profile.dropped_keys, vec!["apiToken".to_string()]);
    assert!(!fragment.contains("sk-x"));
    assert!(row.provider_native_override.is_none());
}

#[test]
fn codex_does_not_guess_between_ambiguous_provider_tables() {
    let settings = json!({"auth":{"OPENAI_API_KEY":"test-key"},
        "config":"[model_providers.a]\nbase_url='https://a.example'\n[model_providers.b]\nbase_url='https://b.example'"});
    assert!(map_cc_switch_row("codex", "Ambiguous", &settings).is_none());
}

#[test]
fn maps_opencode_options_and_skips_incompatible_protocols() {
    let mut settings = json!({"npm":"@ai-sdk/openai-compatible",
        "options":{"apiKey":"test-key","baseURL":"https://example.test/v1"}});
    let row = map_cc_switch_row("opencode", "Compatible", &settings).unwrap();
    assert_eq!(row.api_key.as_deref(), Some("test-key"));
    assert_eq!(row.base_url.as_deref(), Some("https://example.test/v1"));
    settings["npm"] = json!("@ai-sdk/anthropic");
    assert!(map_cc_switch_row("opencode", "Different protocol", &settings).is_none());
}

#[test]
fn skips_unsupported_and_empty_rows() {
    assert!(map_cc_switch_row("openclaw", "Bot", &json!({ "env": { "FOO": "1" } })).is_none());
    assert!(map_cc_switch_row(
        "claude",
        "   ",
        &json!({ "env": { "ANTHROPIC_API_KEY": "x" } })
    )
    .is_none());
    assert!(map_cc_switch_row("claude", "Empty", &json!({ "env": {} })).is_none());
}

#[test]
fn loads_rows_from_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("cc-switch.db");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute(
        "CREATE TABLE providers (
                id TEXT NOT NULL,
                app_type TEXT NOT NULL,
                name TEXT NOT NULL,
                settings_config TEXT NOT NULL,
                PRIMARY KEY (id, app_type)
            )",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO providers (id, app_type, name, settings_config) VALUES (?1, ?2, ?3, ?4)",
        params![
            "p1",
            "claude",
            "Copied",
            json!({"env":{"ANTHROPIC_API_KEY":"sk-1","ANTHROPIC_BASE_URL":"https://a.example"}})
                .to_string(),
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO providers (id, app_type, name, settings_config) VALUES (?1, ?2, ?3, ?4)",
        params![
            "p2",
            "openclaw",
            "Skip",
            json!({"env":{"FOO":"1"}}).to_string()
        ],
    )
    .unwrap();

    let loaded = load_cc_switch_providers(&db_path).unwrap();
    assert_eq!(loaded.candidates.len(), 1);
    assert_eq!(loaded.skipped_unsupported, 1);
    assert_eq!(loaded.candidates[0].name, "Copied");
    assert_eq!(loaded.candidates[0].api_key.as_deref(), Some("sk-1"));
}
