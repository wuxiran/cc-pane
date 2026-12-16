use super::*;
use crate::services::{bot_mesh::RemotePolicy, Bot};
use ops::{apply_update, resets_own_thread};

fn existing() -> Bot {
    let mut bot = create_draft(
        serde_json::from_value(serde_json::json!({"name": "Alice", "engineId": "claude"})).unwrap(),
    )
    .unwrap();
    bot.id = "b1".into();
    // 用户在桌面 UI 里放宽过的权限。
    bot.remote_shared = true;
    bot.remote_policy = RemotePolicy::Full;
    bot.remote_allow_kinds = vec!["execute".into()];
    bot.auto_approve_kinds = vec!["*".into()];
    bot
}

#[test]
fn create_locks_permission_fields_to_most_conservative() {
    let params: McpCreateBotParams = serde_json::from_value(serde_json::json!({
        "name": "Helper", "engineId": " codex ", "persona": "be nice", "avatar": " 🤖 "
    }))
    .unwrap();
    let bot = create_draft(params).unwrap();
    assert!(bot.id.is_empty(), "id is assigned by BotService::save");
    assert_eq!(bot.engine_id, "codex");
    assert_eq!(bot.avatar, "🤖");
    assert!(!bot.remote_shared);
    assert_eq!(bot.remote_policy, RemotePolicy::AskOrigin);
    assert!(bot.remote_allow_kinds.is_empty());
    assert!(bot.auto_approve_kinds.is_empty());
    assert!(!bot.auto_created);
}

#[test]
fn params_reject_permission_fields_instead_of_ignoring_them() {
    for field in [
        "remotePolicy",
        "remoteShared",
        "remoteAllowKinds",
        "autoApproveKinds",
    ] {
        let mut create = serde_json::json!({"name": "x", "engineId": "claude"});
        create[field] = serde_json::json!("full");
        assert!(
            serde_json::from_value::<McpCreateBotParams>(create).is_err(),
            "create_bot must reject {field}"
        );
        let mut update = serde_json::json!({"bot": "b1"});
        update[field] = serde_json::json!(true);
        assert!(
            serde_json::from_value::<McpUpdateBotParams>(update).is_err(),
            "update_bot must reject {field}"
        );
    }
}

#[test]
fn update_keeps_permission_fields_from_disk() {
    let existing = existing();
    let params: McpUpdateBotParams = serde_json::from_value(serde_json::json!({
        "bot": "b1", "name": "Alice 2", "persona": "new", "cwd": "  ", "petId": ""
    }))
    .unwrap();
    let bot = apply_update(&existing, params).unwrap();
    assert_eq!(bot.name, "Alice 2");
    assert_eq!(bot.persona, "new");
    assert_eq!(bot.cwd, None, "blank cwd moves the bot back home");
    assert!(bot.remote_shared);
    assert_eq!(bot.remote_policy, RemotePolicy::Full);
    assert_eq!(bot.remote_allow_kinds, vec!["execute".to_string()]);
    assert_eq!(bot.auto_approve_kinds, vec!["*".to_string()]);
}

#[test]
fn cosmetic_fields_are_bounded() {
    let params: McpCreateBotParams = serde_json::from_value(serde_json::json!({
        "name": "x", "engineId": "claude", "avatar": "a".repeat(17)
    }))
    .unwrap();
    assert!(create_draft(params).is_err());
    let params: McpUpdateBotParams = serde_json::from_value(serde_json::json!({
        "bot": "b1", "color": "c".repeat(33)
    }))
    .unwrap();
    assert!(apply_update(&existing(), params).is_err());
}

#[test]
fn bot_cannot_reset_its_own_thread() {
    let existing = existing();
    let mut draft = existing.clone();
    draft.engine_id = "codex".into();
    assert!(resets_own_thread(Some("b1"), &existing, &draft));
    assert!(!resets_own_thread(Some("other"), &existing, &draft));
    assert!(!resets_own_thread(None, &existing, &draft));
    let mut persona_only = existing.clone();
    persona_only.persona = "changed".into();
    assert!(!resets_own_thread(Some("b1"), &existing, &persona_only));
}

#[tokio::test]
async fn saved_bot_from_mcp_draft_stays_private_and_update_cannot_widen() {
    use crate::services::AcpChatService;
    use cc_panes_core::utils::AppPaths;

    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().to_string_lossy().into_owned();
    let acp = Arc::new(AcpChatService::new(temp.path().join("agent-chats")));
    let service = BotService::new(
        temp.path().join("bots"),
        acp,
        Arc::new(AppPaths::with_config_dir(
            temp.path().join("config"),
            Some(data),
        )),
    );

    let bad_cwd: McpCreateBotParams = serde_json::from_value(serde_json::json!({
        "name": "x", "engineId": "claude", "cwd": temp.path().join("missing")
    }))
    .unwrap();
    let error = service
        .save(create_draft(bad_cwd).unwrap())
        .await
        .unwrap_err();
    assert_eq!(error.code(), Some("BOT_CWD_INVALID"));

    let bad_engine: McpCreateBotParams =
        serde_json::from_value(serde_json::json!({"name": "x", "engineId": "nope"})).unwrap();
    let error = service
        .save(create_draft(bad_engine).unwrap())
        .await
        .unwrap_err();
    assert_eq!(error.code(), Some("ACP_ENGINE_UNKNOWN"));
    assert!(service.engine_ids().iter().any(|id| id == "claude"));

    let params: McpCreateBotParams =
        serde_json::from_value(serde_json::json!({"name": "Helper", "engineId": "claude"}))
            .unwrap();
    let created = service.save(create_draft(params).unwrap()).await.unwrap();
    assert!(!created.id.is_empty());
    assert!(!created.remote_shared);
    assert_eq!(created.remote_policy, RemotePolicy::AskOrigin);

    let found = service.find("helper").unwrap();
    let params: McpUpdateBotParams =
        serde_json::from_value(serde_json::json!({"bot": "helper", "persona": "p"})).unwrap();
    let updated = service
        .save(apply_update(&found, params).unwrap())
        .await
        .unwrap();
    assert_eq!(updated.persona, "p");
    assert!(!updated.remote_shared);
    assert_eq!(updated.remote_policy, RemotePolicy::AskOrigin);
    assert!(updated.auto_approve_kinds.is_empty());
}
