use super::*;

fn provider_model(id: &str) -> ProviderModel {
    ProviderModel {
        id: id.to_string(),
        label: Some(format!("Label {id}")),
        default_effort: None,
        context_window_tokens: None,
        context_size: None,
        hidden: false,
    }
}

fn provider_model_error_code(error: &anyhow::Error) -> Option<&str> {
    error
        .downcast_ref::<crate::utils::error::AppError>()
        .and_then(crate::utils::error::AppError::code)
}

fn make_provider(id: &str, is_default: bool) -> Provider {
    Provider {
        id: id.to_string(),
        name: format!("Provider {}", id),
        provider_type: ProviderType::Anthropic,
        api_key: Some(format!("sk-{}", id)),
        base_url: Some("https://api.example.com".to_string()),
        region: None,
        project_id: None,
        aws_profile: None,
        config_dir: None,
        models: Vec::new(),
        default_model_id: None,
        codex_wire_api: None,
        is_default,
        ..Provider::default()
    }
}

fn make_config_profile_provider(id: &str, config_dir: Option<String>) -> Provider {
    Provider {
        id: id.to_string(),
        name: id.to_string(),
        provider_type: ProviderType::ConfigProfile,
        api_key: None,
        base_url: None,
        region: None,
        project_id: None,
        aws_profile: None,
        config_dir,
        models: Vec::new(),
        default_model_id: None,
        codex_wire_api: None,
        is_default: false,
        ..Provider::default()
    }
}

#[test]
fn normalizes_provider_models_and_promotes_the_first_default() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut provider = make_provider("models-normalized", false);
    provider.models = vec![
        ProviderModel {
            id: "  model-a  ".to_string(),
            label: Some("  Model A  ".to_string()),
            default_effort: Some(" HIGH ".to_string()),
            context_window_tokens: None,
            context_size: None,
            hidden: false,
        },
        provider_model("model-b"),
        ProviderModel {
            id: "model-c".to_string(),
            label: Some("   ".to_string()),
            default_effort: None,
            context_window_tokens: None,
            context_size: None,
            hidden: false,
        },
    ];

    service.add_provider(provider).unwrap();
    let stored = service.get_provider("models-normalized").unwrap();

    assert_eq!(stored.models[0].id, "model-a");
    assert_eq!(stored.models[0].label.as_deref(), Some("Model A"));
    assert_eq!(stored.models[0].default_effort.as_deref(), Some("high"));
    assert_eq!(stored.models[2].label, None);
    assert_eq!(stored.default_model_id.as_deref(), Some("model-a"));
}

#[test]
fn persists_context_window_tokens_and_validates_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);

    for (id, window) in [
        (
            "models-context-window-min",
            MIN_PROVIDER_CONTEXT_WINDOW_TOKENS,
        ),
        (
            "models-context-window-max",
            MAX_PROVIDER_CONTEXT_WINDOW_TOKENS,
        ),
    ] {
        let mut provider = make_provider(id, false);
        provider.models = vec![ProviderModel {
            id: "model-a".to_string(),
            label: Some("Model A".to_string()),
            default_effort: None,
            context_window_tokens: Some(window),
            context_size: None,
            hidden: false,
        }];

        service.add_provider(provider).unwrap();
        assert_eq!(
            service.get_provider(id).unwrap().models[0].context_window_tokens,
            Some(window)
        );
    }

    let persisted_id = "models-context-window-invalid-update";
    let mut persisted = make_provider(persisted_id, false);
    persisted.models = vec![ProviderModel {
        id: "model-a".to_string(),
        label: None,
        default_effort: None,
        context_window_tokens: Some(128_000),
        context_size: None,
        hidden: false,
    }];
    service.add_provider(persisted).unwrap();

    for invalid_window in [
        MIN_PROVIDER_CONTEXT_WINDOW_TOKENS - 1,
        MAX_PROVIDER_CONTEXT_WINDOW_TOKENS + 1,
    ] {
        let mut invalid = service.get_provider(persisted_id).unwrap();
        invalid.models[0].context_window_tokens = Some(invalid_window);
        let error = service.update_provider(invalid).unwrap_err();
        assert_eq!(
            provider_model_error_code(&error),
            Some("PROVIDER_MODEL_INVALID")
        );
        assert_eq!(
            service.get_provider(persisted_id).unwrap().models[0].context_window_tokens,
            Some(128_000)
        );
    }

    let reloaded = new_service(&dir);
    assert_eq!(
        reloaded.get_provider(persisted_id).unwrap().models[0].context_window_tokens,
        Some(128_000)
    );
}

#[test]
fn accepts_provider_model_id_and_label_at_exact_limits() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut provider = make_provider("models-at-limits", false);
    provider.models = vec![ProviderModel {
        id: "i".repeat(MAX_PROVIDER_MODEL_ID_CHARS),
        label: Some("l".repeat(MAX_PROVIDER_MODEL_LABEL_CHARS)),
        default_effort: None,
        context_window_tokens: None,
        context_size: None,
        hidden: false,
    }];

    service.add_provider(provider).unwrap();
    let stored = service.get_provider("models-at-limits").unwrap();

    assert_eq!(
        stored.models[0].id.chars().count(),
        MAX_PROVIDER_MODEL_ID_CHARS
    );
    assert_eq!(
        stored.models[0].label.as_deref().unwrap().chars().count(),
        MAX_PROVIDER_MODEL_LABEL_CHARS
    );
}

#[test]
fn rejects_duplicate_provider_model_ids_after_trimming() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut provider = make_provider("models-duplicate", false);
    provider.models = vec![provider_model("same-model"), provider_model(" same-model ")];

    let error = service.add_provider(provider).unwrap_err().to_string();

    assert!(error.contains("Duplicate Provider model id"));
    assert!(service.list_providers().is_empty());
}

#[test]
fn duplicate_provider_model_ids_return_a_coded_error() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut provider = make_provider("models-duplicate-code", false);
    provider.models = vec![provider_model("same-model"), provider_model(" same-model ")];

    let error = service.add_provider(provider).unwrap_err();

    assert_eq!(
        provider_model_error_code(&error),
        Some("PROVIDER_MODEL_DUPLICATE")
    );
    assert!(service.list_providers().is_empty());
}

#[test]
fn rejects_provider_default_model_missing_from_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut provider = make_provider("models-default-missing", false);
    provider.models = vec![provider_model("model-a")];
    provider.default_model_id = Some("model-missing".to_string());

    let error = service.add_provider(provider).unwrap_err().to_string();

    assert!(error.contains("defaultModelId"));
    assert!(service.list_providers().is_empty());
}

#[test]
fn rejects_provider_model_catalog_over_limit() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut provider = make_provider("models-over-limit", false);
    provider.models = (0..=100)
        .map(|index| provider_model(&format!("model-{index}")))
        .collect();

    let error = service.add_provider(provider).unwrap_err().to_string();

    assert!(error.contains("100"));
    assert!(service.list_providers().is_empty());
}

#[test]
fn accepts_provider_model_catalog_at_exact_limit() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut provider = make_provider("models-at-count-limit", false);
    provider.models = (0..MAX_PROVIDER_MODELS)
        .map(|index| provider_model(&format!("model-{index}")))
        .collect();

    service.add_provider(provider).unwrap();

    assert_eq!(
        service
            .get_provider("models-at-count-limit")
            .unwrap()
            .models
            .len(),
        MAX_PROVIDER_MODELS
    );
}

#[test]
fn rejects_provider_model_ids_with_control_characters() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut provider = make_provider("models-control-character", false);
    provider.models = vec![provider_model("model-a\n--dangerous")];

    let error = service.add_provider(provider).unwrap_err();

    assert_eq!(
        provider_model_error_code(&error),
        Some("PROVIDER_MODEL_INVALID")
    );
    assert!(service.list_providers().is_empty());
}

#[test]
fn rejects_blank_or_oversized_provider_model_fields_with_coded_errors() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);

    let invalid_models = [
        ProviderModel {
            id: "   ".to_string(),
            label: None,
            default_effort: None,
            context_window_tokens: None,
            context_size: None,
            hidden: false,
        },
        ProviderModel {
            id: "i".repeat(MAX_PROVIDER_MODEL_ID_CHARS + 1),
            label: None,
            default_effort: None,
            context_window_tokens: None,
            context_size: None,
            hidden: false,
        },
        ProviderModel {
            id: "valid-id".to_string(),
            label: Some("l".repeat(MAX_PROVIDER_MODEL_LABEL_CHARS + 1)),
            default_effort: None,
            context_window_tokens: None,
            context_size: None,
            hidden: false,
        },
    ];

    for (index, model) in invalid_models.into_iter().enumerate() {
        let mut provider = make_provider(&format!("models-invalid-{index}"), false);
        provider.models = vec![model];
        let error = service.add_provider(provider).unwrap_err();

        assert_eq!(
            provider_model_error_code(&error),
            Some("PROVIDER_MODEL_INVALID")
        );
    }
    assert!(service.list_providers().is_empty());
}

#[test]
fn rejects_unknown_provider_model_default_effort() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut provider = make_provider("models-invalid-effort", false);
    let mut model = provider_model("model-a");
    model.default_effort = Some("turbo".to_string());
    provider.models = vec![model];

    let error = service.add_provider(provider).unwrap_err();

    assert_eq!(
        provider_model_error_code(&error),
        Some("PROVIDER_MODEL_INVALID")
    );
    assert!(error.to_string().contains("defaultEffort"));
    assert!(service.list_providers().is_empty());
}

#[test]
fn rejects_invalid_default_model_ids_with_a_coded_error() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let invalid_defaults = [
        "model-a\n--dangerous".to_string(),
        "i".repeat(MAX_PROVIDER_MODEL_ID_CHARS + 1),
    ];

    for (index, default_model_id) in invalid_defaults.into_iter().enumerate() {
        let mut provider = make_provider(&format!("models-default-invalid-{index}"), false);
        provider.models = vec![provider_model("model-a")];
        provider.default_model_id = Some(default_model_id);
        let error = service.add_provider(provider).unwrap_err();

        assert_eq!(
            provider_model_error_code(&error),
            Some("PROVIDER_MODEL_INVALID")
        );
        assert!(!error.to_string().contains("--dangerous"));
    }
    assert!(service.list_providers().is_empty());
}

#[test]
fn empty_provider_model_catalog_clears_a_blank_default() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut provider = make_provider("models-empty", false);
    provider.default_model_id = Some("   ".to_string());

    service.add_provider(provider).unwrap();

    assert_eq!(
        service
            .get_provider("models-empty")
            .unwrap()
            .default_model_id,
        None
    );
}

#[test]
fn updating_after_removing_the_default_model_promotes_the_first_remaining_model() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut provider = make_provider("models-remove-default", false);
    provider.models = vec![provider_model("model-a"), provider_model("model-b")];
    provider.default_model_id = Some("model-b".to_string());
    service.add_provider(provider).unwrap();

    let mut updated = service.get_provider("models-remove-default").unwrap();
    updated.models.retain(|model| model.id != "model-b");
    updated.default_model_id = None;
    service.update_provider(updated).unwrap();

    let stored = service.get_provider("models-remove-default").unwrap();
    assert_eq!(stored.default_model_id.as_deref(), Some("model-a"));
}

#[test]
fn oversized_provider_config_save_does_not_change_memory_or_disk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("providers.json");
    let service = ProviderService::new(path.clone());
    for index in 0..15 {
        let mut provider = make_provider(&format!("large-{index}"), false);
        provider.api_key = Some("x".repeat(MAX_PROVIDER_SECRET_CHARS));
        service.add_provider(provider).unwrap();
    }
    let count_before = service.list_providers().len();
    let disk_before = std::fs::read(&path).unwrap();
    let mut provider = make_provider("large-over-limit", false);
    provider.api_key = Some("x".repeat(MAX_PROVIDER_SECRET_CHARS));

    let error = service.add_provider(provider).unwrap_err();

    assert!(error.to_string().contains("exceeds"));
    assert_eq!(service.list_providers().len(), count_before);
    assert_eq!(std::fs::read(&path).unwrap(), disk_before);
    assert_eq!(
        ProviderService::new(path).list_providers().len(),
        count_before
    );
}

#[test]
fn separate_service_instances_observe_provider_file_updates() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("providers.json");
    let daemon_service = ProviderService::new(path.clone());
    let desktop_service = ProviderService::new(path);

    desktop_service
        .add_provider(make_provider("fresh-provider", true))
        .unwrap();

    let observed = daemon_service.get_provider("fresh-provider").unwrap();
    assert_eq!(observed.name, "Provider fresh-provider");
    assert_eq!(
        daemon_service
            .get_env_vars(Some("fresh-provider"))
            .get("ANTHROPIC_API_KEY")
            .map(String::as_str),
        Some("sk-fresh-provider")
    );
}

#[test]
fn separate_service_instances_preserve_updates_across_write_paths() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("providers.json");
    let writer_a = ProviderService::new(path.clone());
    let writer_b = ProviderService::new(path.clone());

    writer_a.add_provider(make_provider("a", false)).unwrap();
    writer_b.add_provider(make_provider("b", false)).unwrap();
    writer_a
        .add_provider_unique(make_provider("c", false))
        .unwrap();

    let mut updated_c = make_provider("c", false);
    updated_c.name = "updated-c".to_string();
    writer_b.update_provider(updated_c).unwrap();
    writer_a.set_default("c").unwrap();
    writer_b.set_default_for_cli("codex", "c").unwrap();
    writer_a.remove_provider("a").unwrap();

    let reloaded = ProviderService::new(path);
    assert_eq!(
        reloaded
            .list_providers()
            .iter()
            .map(|provider| provider.id.as_str())
            .collect::<Vec<_>>(),
        vec!["b", "c"]
    );
    assert_eq!(reloaded.get_provider("c").unwrap().name, "updated-c");
    assert_eq!(
        reloaded.get_default_provider_id("claude").as_deref(),
        Some("c")
    );
    assert_eq!(
        reloaded.get_default_provider_id("codex").as_deref(),
        Some("c")
    );
}

fn new_service(dir: &tempfile::TempDir) -> ProviderService {
    ProviderService::new(dir.path().join("providers.json"))
}

fn write_cc_switch_db(path: &std::path::Path, rows: &[(&str, &str, &str, serde_json::Value)]) {
    let conn = rusqlite::Connection::open(path).unwrap();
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
    for (id, app_type, name, settings) in rows {
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![id, app_type, name, settings.to_string()],
        )
        .unwrap();
    }
}

#[test]
fn import_cc_switch_copies_new_rows_and_skips_duplicates_without_changing_default() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service
        .add_provider(make_provider("existing", true))
        .unwrap();
    let db_path = dir.path().join("cc-switch.db");
    write_cc_switch_db(
        &db_path,
        &[
            (
                "p1",
                "claude",
                "Provider existing",
                serde_json::json!({"env":{"ANTHROPIC_API_KEY":"sk-existing","ANTHROPIC_BASE_URL":"https://api.example.com"}}),
            ),
            (
                "p2",
                "claude",
                "Imported Relay",
                serde_json::json!({"env":{"ANTHROPIC_AUTH_TOKEN":"sk-new","ANTHROPIC_BASE_URL":"https://relay.example"}}),
            ),
            (
                "p3",
                "openclaw",
                "Nope",
                serde_json::json!({"env":{"FOO":"1"}}),
            ),
        ],
    );

    let report = service.import_cc_switch_providers(Some(&db_path)).unwrap();
    assert_eq!(report.imported, 1);
    assert_eq!(report.skipped_duplicate, 1);
    assert_eq!(report.skipped_unsupported, 1);

    let names: Vec<_> = service
        .list_providers()
        .into_iter()
        .map(|provider| provider.name)
        .collect();
    assert!(names.contains(&"Imported Relay".to_string()));
    assert_eq!(
        service.get_default_provider_id("claude").as_deref(),
        Some("existing")
    );
    let imported = service
        .list_providers()
        .into_iter()
        .find(|provider| provider.name == "Imported Relay")
        .unwrap();
    // 抄来的密钥落在默认账号上（不再挂在 Provider 上），照常解析成环境变量。
    assert_eq!(imported.api_key, None);
    assert_eq!(
        service
            .get_env_vars(Some(&imported.id))
            .get("ANTHROPIC_API_KEY")
            .map(String::as_str),
        Some("sk-new")
    );
    assert!(!imported.is_default);
}

#[test]
fn external_magpie_preview_marks_duplicates_and_import_takes_only_selected_keys() {
    use crate::services::external_provider_import::ExternalProviderSource;
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    // 与 CC-Panes 自己的 providers.json 同名：放进子目录，免得被服务写回覆盖
    let magpie_dir = dir.path().join("magpie");
    std::fs::create_dir_all(&magpie_dir).unwrap();
    let path = magpie_dir.join("providers.json");
    std::fs::write(
        &path,
        r#"{"providers":[
                {"id":"relay","name":"Relay","key":"sk-r","anthropic":"https://relay.example","responses":"https://relay.example/v1"},
                {"id":"gem","name":"Gem","key":"sk-g","gemini":"https://gem.example"}
            ]}"#,
    )
    .unwrap();

    let preview = service
        .preview_external_providers(ExternalProviderSource::Magpie, Some(&path))
        .unwrap();
    assert!(preview.available);
    assert_eq!(preview.candidates.len(), 3);
    assert!(preview.candidates.iter().all(|c| !c.duplicate && c.has_key));

    let claude_key = preview
        .candidates
        .iter()
        .find(|c| c.name == "Relay (Claude)")
        .unwrap()
        .key
        .clone();
    let report = service
        .import_external_providers(
            ExternalProviderSource::Magpie,
            Some(&[claude_key.clone()]),
            Some(&path),
        )
        .unwrap();
    assert_eq!(report.imported, 1);
    let imported = service
        .list_providers()
        .into_iter()
        .find(|p| p.name == "Relay (Claude)")
        .unwrap();
    assert_eq!(
        service
            .get_env_vars(Some(&imported.id))
            .get("ANTHROPIC_API_KEY")
            .map(String::as_str),
        Some("sk-r")
    );

    let again = service
        .preview_external_providers(ExternalProviderSource::Magpie, Some(&path))
        .unwrap();
    let claude = again
        .candidates
        .iter()
        .find(|c| c.key == claude_key)
        .unwrap();
    assert!(claude.duplicate);
    assert_eq!(again.candidates.iter().filter(|c| c.duplicate).count(), 1);

    let report = service
        .import_external_providers(ExternalProviderSource::Magpie, None, Some(&path))
        .unwrap();
    assert_eq!(report.imported, 2);
    assert_eq!(report.skipped_duplicate, 1);
}

#[test]
fn external_preview_missing_source_is_unavailable_not_an_error() {
    use crate::services::external_provider_import::ExternalProviderSource;
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let preview = service
        .preview_external_providers(
            ExternalProviderSource::Magpie,
            Some(&dir.path().join("missing.json")),
        )
        .unwrap();
    assert!(!preview.available);
    assert!(preview.candidates.is_empty());
}

#[test]
fn import_cc_switch_missing_db_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let error = service
        .import_cc_switch_providers(Some(&dir.path().join("missing.db")))
        .unwrap_err()
        .to_string();
    assert!(error.contains("not found"));
}

#[test]
fn import_cc_switch_duplicates_at_capacity_is_a_noop() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut current = service.lock_latest_config();
    let mut next = current.clone();
    // 直接写内部配置，绕过了 add_provider：手动归一成账号结构（与正常入库一致）。
    next.providers = (0..MAX_PROVIDER_COUNT)
        .map(|i| {
            ProviderService::normalize_legacy_provider(make_provider(
                &format!("existing-{i}"),
                false,
            ))
            .unwrap()
        })
        .collect();
    service.commit_config(&mut current, next).unwrap();
    drop(current);
    let before = std::fs::read(dir.path().join("providers.json")).unwrap();
    let source = dir.path().join("cc-switch.db");
    write_cc_switch_db(
        &source,
        &[(
            "one",
            "claude",
            "Provider existing-0",
            serde_json::json!({"env":{"ANTHROPIC_API_KEY":"different-key","ANTHROPIC_BASE_URL":"https://api.example.com"}}),
        )],
    );
    let report = service.import_cc_switch_providers(Some(&source)).unwrap();
    assert_eq!(report.imported, 0);
    assert_eq!(report.skipped_duplicate, 1);
    assert_eq!(
        std::fs::read(dir.path().join("providers.json")).unwrap(),
        before
    );
}

#[test]
fn import_cc_switch_invalid_later_row_does_not_commit_partial_changes() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service
        .add_provider(make_provider("existing", true))
        .unwrap();
    let before = std::fs::read(dir.path().join("providers.json")).unwrap();
    let source = dir.path().join("cc-switch.db");
    write_cc_switch_db(
        &source,
        &[
            (
                "valid",
                "claude",
                "Valid",
                serde_json::json!({"env":{"ANTHROPIC_API_KEY":"test-key"}}),
            ),
            (
                "invalid",
                "claude",
                "Invalid",
                serde_json::json!({"env":{"ANTHROPIC_BASE_URL":"file:///invalid"}}),
            ),
        ],
    );
    let source_before = std::fs::read(&source).unwrap();
    assert!(service.import_cc_switch_providers(Some(&source)).is_err());
    assert_eq!(service.list_providers().len(), 1);
    assert_eq!(
        std::fs::read(dir.path().join("providers.json")).unwrap(),
        before
    );
    assert_eq!(std::fs::read(&source).unwrap(), source_before);
}

#[test]
fn missing_config_file_yields_empty_providers() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    assert!(service.list_providers().is_empty());
    assert!(service.get_default_provider().is_none());
    assert!(service.get_provider("nope").is_none());
}

#[test]
fn corrupt_config_file_falls_back_to_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("providers.json");
    std::fs::write(&path, "{ not json").unwrap();
    let service = ProviderService::new(path);
    assert!(service.list_providers().is_empty());
}

#[test]
fn load_from_file_filters_out_legacy_media_providers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("providers.json");
    // 模拟老数据：一个 provider_type="media" 的条目 + 一个正常条目
    let json = serde_json::json!({
        "providers": [
            {
                "id": "media-provider",
                "name": "Old Media Provider",
                "providerType": "media",
                "apiKey": "sk-old",
                "baseUrl": "https://image-api.example.com"
            },
            {
                "id": "normal-provider",
                "name": "Anthropic Provider",
                "providerType": "anthropic",
                "apiKey": "sk-anthropic",
                "baseUrl": "https://api.anthropic.com"
            }
        ],
        "defaultProviderIds": {},
        "defaultProviderIdsVersion": 2,
        "defaultIsSystem": false
    });
    std::fs::write(&path, serde_json::to_string_pretty(&json).unwrap()).unwrap();

    let service = ProviderService::new(path);

    // media 条目被丢弃
    assert_eq!(service.list_providers().len(), 1);
    assert!(service.get_provider("media-provider").is_none());
    // 正常条目保留
    let normal = service.get_provider("normal-provider").unwrap();
    assert_eq!(normal.name, "Anthropic Provider");
    assert_eq!(normal.provider_type, ProviderType::Anthropic);
}

#[test]
fn first_added_provider_becomes_default_only_for_its_native_cli() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);

    service.add_provider(make_provider("a", false)).unwrap();

    let providers = service.list_providers();
    assert_eq!(providers.len(), 1);
    assert!(providers[0].is_default);
    assert_eq!(service.get_default_provider().unwrap().id, "a");
    assert_eq!(
        service.get_default_provider_id("claude").as_deref(),
        Some("a")
    );
    assert_eq!(service.get_default_provider_id("opencode"), None);
    assert_eq!(service.get_default_provider_id("codex"), None);
}

#[test]
fn legacy_fanned_out_defaults_are_reduced_to_native_cli_mappings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("providers.json");
    let mut anthropic = make_provider("anthropic-provider", true);
    anthropic.provider_type = ProviderType::Anthropic;
    let mut open_ai = make_provider("openai-provider", true);
    open_ai.provider_type = ProviderType::OpenAI;
    let mut default_provider_ids = PROVIDER_CLI_TOOLS
        .into_iter()
        .map(|cli_tool| (cli_tool.to_string(), anthropic.id.clone()))
        .collect::<HashMap<_, _>>();
    default_provider_ids.insert("codex".to_string(), open_ai.id.clone());
    let config = ProviderConfig {
        schema_version: 0,
        providers: vec![anthropic, open_ai],
        default_provider_ids,
        default_provider_ids_version: 0,
        default_is_system: false,
    };
    std::fs::write(&path, serde_json::to_string(&config).unwrap()).unwrap();

    let service = ProviderService::new(path);

    assert_eq!(
        service.get_default_provider_id("claude").as_deref(),
        Some("anthropic-provider")
    );
    assert_eq!(
        service.get_default_provider_id("codex").as_deref(),
        Some("openai-provider")
    );
    assert_eq!(service.get_default_provider_id("opencode"), None);
    assert_eq!(service.system_provider_info().default_provider_ids.len(), 2);
}

#[test]
fn adding_default_provider_clears_other_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service.add_provider(make_provider("a", false)).unwrap();
    service.add_provider(make_provider("b", true)).unwrap();

    let providers = service.list_providers();
    let a = providers.iter().find(|p| p.id == "a").unwrap();
    let b = providers.iter().find(|p| p.id == "b").unwrap();
    assert!(!a.is_default);
    assert!(b.is_default);
}

#[test]
fn add_persists_to_file_for_new_instance() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("providers.json");
    {
        let service = ProviderService::new(path.clone());
        service.add_provider(make_provider("a", false)).unwrap();
    }
    let reloaded = ProviderService::new(path);
    assert_eq!(reloaded.list_providers().len(), 1);
    assert_eq!(reloaded.get_provider("a").unwrap().id, "a");
}

#[test]
fn update_provider_not_found_is_error() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    assert!(service
        .update_provider(make_provider("ghost", false))
        .is_err());
}

#[test]
fn update_provider_replaces_and_handles_default_flag() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service.add_provider(make_provider("a", false)).unwrap();
    service.add_provider(make_provider("b", false)).unwrap();
    // a 目前是默认（第一个自动设默认）
    assert_eq!(service.get_default_provider().unwrap().id, "a");

    let mut updated_b = make_provider("b", true);
    updated_b.name = "renamed".to_string();
    service.update_provider(updated_b).unwrap();

    let b = service.get_provider("b").unwrap();
    assert_eq!(b.name, "renamed");
    assert!(b.is_default);
    assert!(!service.get_provider("a").unwrap().is_default);
}

#[test]
fn update_provider_keeps_import_source_when_payload_omits_it() {
    use crate::models::provider::{ProviderOrigin, ProviderOriginKind};
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let origin = ProviderOrigin {
        kind: ProviderOriginKind::CcSwitch,
        external_id: Some("ext-1".to_string()),
        imported_at: Some("2026-01-01T00:00:00Z".to_string()),
        fingerprint: Some("fp".to_string()),
    };
    let mut imported = make_provider("a", false);
    imported.source = Some(origin.clone());
    service.add_provider(imported).unwrap();

    let mut edited = make_provider("a", false);
    edited.name = "renamed".to_string();
    edited.source = None;
    service.update_provider(edited).unwrap();

    let stored = service.get_provider("a").unwrap();
    assert_eq!(stored.name, "renamed");
    assert_eq!(stored.source, Some(origin));
}

#[test]
fn provider_alerts_default_on_and_survive_updates_without_them() {
    use crate::models::provider::ProviderAlerts;
    let parsed: ProviderAlerts = serde_json::from_str("{}").unwrap();
    assert_eq!(parsed, ProviderAlerts::default());
    assert!(parsed.cache_low && parsed.injection);

    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut a = make_provider("a", false);
    a.alerts = Some(ProviderAlerts {
        cache_low: false,
        injection: true,
    });
    service.add_provider(a).unwrap();

    // 不带提醒开关的保存沿用已存的选择
    let mut renamed = make_provider("a", false);
    renamed.name = "renamed".to_string();
    service.update_provider(renamed).unwrap();
    let alerts = service.get_provider("a").unwrap().alerts.unwrap();
    assert!(!alerts.cache_low && alerts.injection);
}

#[test]
fn remove_default_provider_returns_cli_to_native_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service.add_provider(make_provider("a", false)).unwrap();
    service.add_provider(make_provider("b", false)).unwrap();

    service.remove_provider("a").unwrap();

    let providers = service.list_providers();
    assert_eq!(providers.len(), 1);
    assert_eq!(providers[0].id, "b");
    assert!(!providers[0].is_default);
    assert_eq!(service.get_default_provider_id("claude"), None);
}

#[test]
fn remove_non_default_keeps_default_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service.add_provider(make_provider("a", false)).unwrap();
    service.add_provider(make_provider("b", false)).unwrap();

    service.remove_provider("b").unwrap();

    assert_eq!(service.get_default_provider().unwrap().id, "a");
}

#[test]
fn remove_unknown_provider_is_noop_ok() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service.add_provider(make_provider("a", false)).unwrap();
    service.remove_provider("ghost").unwrap();
    assert_eq!(service.list_providers().len(), 1);
}

#[test]
fn set_default_switches_exclusively() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service.add_provider(make_provider("a", false)).unwrap();
    service.add_provider(make_provider("b", false)).unwrap();

    service.set_default("b").unwrap();

    assert!(!service.get_provider("a").unwrap().is_default);
    assert!(service.get_provider("b").unwrap().is_default);
}

#[test]
fn real_provider_default_persists_across_service_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("providers.json");
    {
        let service = ProviderService::new(path.clone());
        service.add_provider(make_provider("a", false)).unwrap();
        service.add_provider(make_provider("b", false)).unwrap();
        service.set_default("b").unwrap();
    }

    let reloaded = ProviderService::new(path);

    assert_eq!(reloaded.get_default_provider().unwrap().id, "b");
    assert!(reloaded.get_provider("b").unwrap().is_default);
    assert!(!reloaded.system_provider_info().default_is_system);
}

#[test]
fn cli_defaults_are_independent_and_persist_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("providers.json");
    {
        let service = ProviderService::new(path.clone());
        service
            .add_provider(make_provider("claude-provider", false))
            .unwrap();
        service
            .add_provider(make_provider("codex-provider", false))
            .unwrap();
        service
            .set_default_for_cli("claude", "claude-provider")
            .unwrap();
        service
            .set_default_for_cli("codex", "codex-provider")
            .unwrap();
    }

    let reloaded = ProviderService::new(path);
    assert_eq!(
        reloaded.get_default_provider_id("claude").as_deref(),
        Some("claude-provider")
    );
    assert_eq!(
        reloaded.get_default_provider_id("codex").as_deref(),
        Some("codex-provider")
    );
    assert_eq!(
        reloaded.get_default_provider_for_cli("claude").unwrap().id,
        "claude-provider"
    );
    assert_eq!(
        reloaded.get_default_provider_for_cli("codex").unwrap().id,
        "codex-provider"
    );
}

#[test]
fn system_default_is_scoped_to_one_cli() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service
        .add_provider(make_provider("managed", false))
        .unwrap();
    service
        .set_default_for_cli("claude", SYSTEM_PROVIDER_ID)
        .unwrap();
    service.set_default_for_cli("codex", "managed").unwrap();

    let info = service.system_provider_info();
    assert_eq!(
        info.default_provider_ids.get("claude").map(String::as_str),
        Some(SYSTEM_PROVIDER_ID)
    );
    assert_eq!(
        info.default_provider_ids.get("codex").map(String::as_str),
        Some("managed")
    );
}

#[test]
fn get_default_provider_falls_back_to_first_when_none_marked() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("providers.json");
    // 手写配置：两个 provider 都没有 default 标记
    let config = ProviderConfig {
        schema_version: 0,
        providers: vec![make_provider("a", false), make_provider("b", false)],
        ..Default::default()
    };
    std::fs::write(&path, serde_json::to_string(&config).unwrap()).unwrap();

    let service = ProviderService::new(path);
    assert_eq!(service.get_default_provider().unwrap().id, "a");
}

#[test]
fn set_default_system_clears_provider_defaults_and_persists() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("providers.json");
    {
        let service = ProviderService::new(path.clone());
        service.add_provider(make_provider("a", false)).unwrap();
        assert!(service.get_provider("a").unwrap().is_default);

        service
            .set_default(crate::models::provider::SYSTEM_PROVIDER_ID)
            .unwrap();

        assert!(!service.get_provider("a").unwrap().is_default);
        assert!(service.system_provider_info().default_is_system);
        // 保留 id 仍不得落入 providers 列表
        assert!(service
            .get_provider(crate::models::provider::SYSTEM_PROVIDER_ID)
            .is_none());
    }
    // 重启（新实例读盘）后仍生效
    let reloaded = ProviderService::new(path);
    assert!(reloaded.system_provider_info().default_is_system);
    assert!(!reloaded.get_provider("a").unwrap().is_default);
}

#[test]
fn set_default_real_provider_resets_system_flag() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service.add_provider(make_provider("a", false)).unwrap();
    service
        .set_default(crate::models::provider::SYSTEM_PROVIDER_ID)
        .unwrap();
    assert!(service.system_provider_info().default_is_system);

    service.set_default("a").unwrap();

    assert!(!service.system_provider_info().default_is_system);
    assert!(service.get_provider("a").unwrap().is_default);
}

#[test]
fn adding_first_provider_does_not_steal_system_default() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service
        .set_default(crate::models::provider::SYSTEM_PROVIDER_ID)
        .unwrap();

    service.add_provider(make_provider("a", false)).unwrap();

    assert!(!service.get_provider("a").unwrap().is_default);
    assert!(service.system_provider_info().default_is_system);
}

#[test]
fn marking_a_provider_default_via_add_or_update_resets_system_flag() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service
        .set_default(crate::models::provider::SYSTEM_PROVIDER_ID)
        .unwrap();

    service.add_provider(make_provider("a", true)).unwrap();
    assert!(!service.system_provider_info().default_is_system);

    service
        .set_default(crate::models::provider::SYSTEM_PROVIDER_ID)
        .unwrap();
    service.update_provider(make_provider("a", true)).unwrap();
    assert!(!service.system_provider_info().default_is_system);
}

#[test]
fn system_provider_info_reports_hit_env_keys_without_values() {
    // 刻意避开 system_provider_active_true_when_anthropic_env_set 用的 AUTH_TOKEN：
    // 进程级 env 是全局共享的，两个用例并行改同一个 key 会互相打架。
    const KEY: &str = "ANTHROPIC_BASE_URL";
    const VALUE: &str = "https://secret.example.com";
    let saved = std::env::var(KEY).ok();
    std::env::set_var(KEY, VALUE);

    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let info = service.system_provider_info();

    match saved {
        Some(v) => std::env::set_var(KEY, v),
        None => std::env::remove_var(KEY),
    }

    assert!(info.active);
    assert!(info.env_keys.contains(&KEY.to_string()));
    // 只回传键名，值绝不外泄
    assert!(!info.env_keys.iter().any(|k| k.contains(VALUE)));
}

#[test]
fn get_env_vars_without_a_real_provider_injects_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    // 即便存了个默认 provider：不选、选不存在的 id、选「系统」都不注入。
    service.add_provider(make_provider("a", true)).unwrap();
    for id in [
        None,
        Some("ghost"),
        Some(crate::models::provider::SYSTEM_PROVIDER_ID),
    ] {
        assert!(service.get_env_vars(id).is_empty(), "id: {id:?}");
    }
}

#[test]
fn add_and_update_reject_reserved_system_id() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut sys = make_provider(crate::models::provider::SYSTEM_PROVIDER_ID, false);
    sys.name = "spoof".to_string();
    assert!(service.add_provider(sys.clone()).is_err());
    assert!(service.update_provider(sys).is_err());
    // 保留 id 不得进入持久化列表
    assert!(service
        .get_provider(crate::models::provider::SYSTEM_PROVIDER_ID)
        .is_none());
}

#[test]
fn system_provider_active_true_when_anthropic_env_set() {
    // 该用例改写进程级 env，用一个平时不存在的专用 key，测完恢复原值，
    // 避免污染其它用例或本机真实的 ANTHROPIC_API_KEY。
    const KEY: &str = "ANTHROPIC_AUTH_TOKEN";
    let saved = std::env::var(KEY).ok();
    std::env::set_var(KEY, "sk-test");
    let active = ProviderService::system_provider_active();
    match saved {
        Some(v) => std::env::set_var(KEY, v),
        None => std::env::remove_var(KEY),
    }
    assert!(active);
}

#[test]
fn get_env_vars_anthropic_provider_maps_key_and_base_url() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service.add_provider(make_provider("a", true)).unwrap();

    let vars = service.get_env_vars(Some("a"));
    assert_eq!(vars.get("ANTHROPIC_API_KEY"), Some(&"sk-a".to_string()));
    assert_eq!(
        vars.get("ANTHROPIC_BASE_URL"),
        Some(&"https://api.example.com".to_string())
    );
}

#[test]
fn config_profile_directory_mode_sets_claude_config_dir() {
    let dir = tempfile::tempdir().unwrap();
    let profile_dir = dir.path().join("profile");
    std::fs::create_dir_all(&profile_dir).unwrap();
    let service = new_service(&dir);
    service
        .add_provider(make_config_profile_provider(
            "p",
            Some(profile_dir.to_string_lossy().to_string()),
        ))
        .unwrap();

    let vars = service.get_env_vars(Some("p"));
    assert_eq!(
        vars.get("CLAUDE_CONFIG_DIR"),
        Some(&profile_dir.to_string_lossy().to_string())
    );
}

#[test]
fn config_profile_file_mode_parses_env_field() {
    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join("profile.json");
    std::fs::write(
        &config_file,
        r#"{"env": {"ANTHROPIC_API_KEY": "sk-from-file", "IGNORED_NUM": 42}}"#,
    )
    .unwrap();
    let service = new_service(&dir);
    service
        .add_provider(make_config_profile_provider(
            "p",
            Some(config_file.to_string_lossy().to_string()),
        ))
        .unwrap();

    let vars = service.get_env_vars(Some("p"));
    assert_eq!(
        vars.get("ANTHROPIC_API_KEY"),
        Some(&"sk-from-file".to_string())
    );
    // 非字符串值被跳过
    assert!(!vars.contains_key("IGNORED_NUM"));
}

#[test]
fn config_profile_unusable_file_returns_empty() {
    // 文件没有 env 字段 / 不是合法 JSON：都回落空集。
    for (name, content) in [
        ("no-env.json", r#"{"other": true}"#),
        ("invalid.json", "not json at all"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let config_file = dir.path().join(name);
        std::fs::write(&config_file, content).unwrap();
        let service = new_service(&dir);
        service
            .add_provider(make_config_profile_provider(
                "p",
                Some(config_file.to_string_lossy().to_string()),
            ))
            .unwrap();

        assert!(service.get_env_vars(Some("p")).is_empty(), "{name}");
    }

    // 路径不存在 / 未配置路径
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service
        .add_provider(make_config_profile_provider(
            "p",
            Some(dir.path().join("nope").to_string_lossy().to_string()),
        ))
        .unwrap();
    assert!(service.get_env_vars(Some("p")).is_empty());

    let service2 = new_service(&dir);
    service2
        .add_provider(make_config_profile_provider("q", None))
        .unwrap();
    assert!(service2.get_env_vars(Some("q")).is_empty());
}

#[test]
fn rejects_duplicate_or_invalid_provider_ids_without_overwriting_existing_data() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    service
        .add_provider(make_provider("stable-id", false))
        .unwrap();

    assert!(service
        .add_provider(make_provider("stable-id", false))
        .is_err());
    assert!(service
        .add_provider(make_provider("../escape", false))
        .is_err());
    assert_eq!(service.list_providers().len(), 1);
}

#[test]
fn rejects_oversized_provider_fields() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut provider = make_provider("large-secret", false);
    provider.api_key = Some("x".repeat(MAX_PROVIDER_SECRET_CHARS + 1));

    let error = service.add_provider(provider).unwrap_err().to_string();
    assert!(error.contains("apiKey"));
    assert!(!error.contains(&"x".repeat(100)));
}

#[test]
fn config_profile_filters_invalid_env_keys_and_rejects_too_many_items() {
    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join("profile.json");
    std::fs::write(
        &config_file,
        r#"{"env":{"GOOD_KEY":"value","bad-key":"secret","2BAD":"secret"}}"#,
    )
    .unwrap();
    let vars = ProviderService::parse_env_config_file(&config_file).unwrap();
    assert_eq!(vars.get("GOOD_KEY").map(String::as_str), Some("value"));
    assert!(!vars.contains_key("bad-key"));
    assert!(!vars.contains_key("2BAD"));

    let env = (0..=MAX_CONFIG_ENV_ITEMS)
        .map(|index| (format!("KEY_{index}"), serde_json::json!("value")))
        .collect::<serde_json::Map<_, _>>();
    std::fs::write(&config_file, serde_json::json!({ "env": env }).to_string()).unwrap();
    assert!(ProviderService::parse_env_config_file(&config_file).is_err());
}

#[test]
fn normalizes_launch_commands_and_rejects_bad_values() {
    let dir = tempfile::tempdir().unwrap();
    let service = new_service(&dir);
    let mut provider = make_provider("launcher", false);
    provider.launch_commands = [
        ("claude".to_string(), "  claude-wrapper  ".to_string()),
        ("codex".to_string(), "   ".to_string()),
    ]
    .into_iter()
    .collect();
    service.add_provider(provider).unwrap();
    let stored = service.get_provider("launcher").unwrap();
    assert_eq!(stored.launch_command_for("claude"), Some("claude-wrapper"));
    assert!(!stored.launch_commands.contains_key("codex"));

    let mut bad = make_provider("launcher-bad", false);
    bad.launch_commands
        .insert("claude".to_string(), "wrapper\nrm -rf".to_string());
    assert!(service.add_provider(bad).is_err());

    let mut bad_id = make_provider("launcher-bad-id", false);
    bad_id
        .launch_commands
        .insert("Claude Code".to_string(), "wrapper".to_string());
    assert!(service.add_provider(bad_id).is_err());
}
