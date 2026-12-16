use super::*;
use std::sync::Arc;

use crate::services::AcpChatService;
use crate::utils::AppPaths;

fn service() -> (tempfile::TempDir, BotService) {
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
    (temp, service)
}

#[test]
fn name_falls_back_to_engine_id_and_is_bounded() {
    assert_eq!(engine_bot_name(" Codex ", "codex"), "Codex");
    assert_eq!(engine_bot_name("", "codex"), "codex");
    assert_eq!(
        engine_bot_name(&"长".repeat(60), "x").chars().count(),
        NAME_MAX
    );
}

#[tokio::test]
async fn engine_bot_is_reused_per_engine_and_cwd() {
    let (temp, service) = service();
    let repo = temp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = repo.to_string_lossy().into_owned();

    let first = service
        .ensure_engine_bot("claude", Some(&repo))
        .await
        .unwrap();
    assert!(first.auto_created);
    assert!(
        !first.remote_shared,
        "auto-created bots are private by default"
    );
    assert_eq!(first.cwd.as_deref(), Some(repo.as_str()));
    let again = service
        .ensure_engine_bot("claude", Some(&format!(" {repo} ")))
        .await
        .unwrap();
    assert_eq!(again.id, first.id, "same engine + cwd reuses the bot");

    let home = service.ensure_engine_bot("claude", None).await.unwrap();
    assert_ne!(home.id, first.id, "different cwd gets its own bot");
    assert!(home.cwd.is_none());
    let missing = service
        .ensure_engine_bot("claude", Some("/definitely/not/here"))
        .await
        .unwrap();
    assert_eq!(missing.id, home.id, "missing cwd falls back to home mode");
    assert_eq!(service.list_bots().len(), 2);
}

#[tokio::test]
async fn hand_made_bot_is_not_taken_over_and_flag_survives_edits() {
    let (_temp, service) = service();
    let mut manual = service.ensure_engine_bot("claude", None).await.unwrap();
    // 编辑器提交时带的 autoCreated 不算数：身份以磁盘为准。
    manual.persona = "be terse".into();
    manual.auto_created = false;
    let saved = service.save(manual.clone()).await.unwrap();
    assert!(saved.auto_created);

    let mut draft = saved.clone();
    draft.id = String::new();
    draft.auto_created = false;
    let hand = service.save(draft).await.unwrap();
    assert!(!hand.auto_created);
    let reused = service.ensure_engine_bot("claude", None).await.unwrap();
    assert_eq!(reused.id, saved.id);
}

#[tokio::test]
async fn unknown_engine_is_rejected() {
    let (_temp, service) = service();
    assert!(service
        .ensure_engine_bot("no-such-engine", None)
        .await
        .is_err());
    assert!(service.list_bots().is_empty());
}
