//! bot_service 单元测试（拆出以保持主文件 <800 行）。
use super::*;
use serde_json::json;
use std::time::Duration;

fn event(chat_id: &str, kind: &str, payload: Value) -> AcpChatEvent {
    AcpChatEvent {
        chat_id: chat_id.into(),
        kind: kind.into(),
        payload,
    }
}

fn chunk(chat_id: &str, text: &str) -> AcpChatEvent {
    event(
        chat_id,
        "update",
        json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}}),
    )
}

fn bot(name: &str, persona: &str) -> Bot {
    Bot {
        id: "b1".into(),
        name: name.into(),
        avatar: String::new(),
        color: String::new(),
        persona: persona.into(),
        engine_id: "claude".into(),
        cwd: None,
        auto_approve_kinds: vec![],
        acp_session_id: None,
        remote_shared: true,
        remote_policy: Default::default(),
        remote_allow_kinds: vec![],
        created_at: 0,
        updated_at: 0,
        auto_created: false,
        pet_id: None,
    }
}

#[test]
fn reply_joins_main_agent_chunks_until_turn_end() {
    let events = vec![
        // 排队期间界面里那一轮的输出，以及别的 IM 消息的公告：都不算。
        chunk("bot-a", "desktop turn"),
        event("bot-a", "turn_ended", json!({"stopReason": "end_turn"})),
        event(
            "bot-a",
            EXTERNAL_PROMPT_EVENT_KIND,
            json!({"text": "x", "promptId": "p0"}),
        ),
        event(
            "bot-a",
            EXTERNAL_PROMPT_EVENT_KIND,
            json!({"text": "hi", "promptId": "p1"}),
        ),
        chunk("bot-a", "Hel"),
        chunk("bot-other", "noise"),
        event(
            "bot-a",
            "update",
            json!({"update": {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "thinking"}}}),
        ),
        event(
            "bot-a",
            "update",
            json!({"update": {"sessionUpdate": "agent_message_chunk", "_meta": {"claudeCode": {"parentToolUseId": "t1"}}, "content": {"type": "text", "text": "sub"}}}),
        ),
        chunk("bot-a", "lo "),
        event("bot-a", "turn_ended", json!({"stopReason": "end_turn"})),
        chunk("bot-a", "next turn"),
    ];
    assert_eq!(collect_reply_text("bot-a", "p1", events.iter()), "Hello");
}

#[test]
fn reply_empty_without_chunks() {
    let events = [
        event(
            "bot-a",
            EXTERNAL_PROMPT_EVENT_KIND,
            json!({"promptId": "p"}),
        ),
        event("bot-a", "turn_ended", json!({})),
    ];
    assert_eq!(collect_reply_text("bot-a", "p", events.iter()), "");
    // 没见到本条公告（例如被拒绝）就什么都不收。
    let events = [chunk("bot-a", "other turn")];
    assert_eq!(collect_reply_text("bot-a", "p", events.iter()), "");
}

#[test]
fn engine_or_cwd_change_resets_the_thread() {
    let base = bot("a", "");
    let mut same = base.clone();
    same.persona = "new persona".into();
    same.cwd = Some("  ".into());
    assert!(!thread_identity_changed(&base, &same));
    let mut engine = base.clone();
    engine.engine_id = "codex".into();
    assert!(thread_identity_changed(&base, &engine));
    let mut cwd = base.clone();
    cwd.cwd = Some("/repo".into());
    assert!(thread_identity_changed(&base, &cwd));
    let mut trimmed = cwd.clone();
    trimmed.cwd = Some(" /repo ".into());
    assert!(!thread_identity_changed(&cwd, &trimmed));
}

#[test]
fn persona_markdown_falls_back_to_default() {
    let md = persona_markdown(&bot("小助", "  "));
    assert!(md.starts_with("# 小助"));
    assert!(md.contains("乐于助人"));
    let md = persona_markdown(&bot("Rev", "You review PRs."));
    assert!(md.contains("You review PRs."));
}

#[test]
fn preamble_only_when_persona_present() {
    assert!(persona_preamble(&bot("a", "")).is_none());
    let text = persona_preamble(&bot("a", "be terse")).unwrap();
    assert!(text.contains("be terse"));
}

#[test]
fn bot_ids_are_path_safe() {
    assert!(valid_bot_id("8b0c-1_a"));
    assert!(!valid_bot_id("../etc"));
    assert!(!valid_bot_id(""));
    assert_eq!(bot_chat_id("x"), "bot-x");
}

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

/// IM 长回合持有的是队列锁；开新话题 / 删除只要生命周期锁，不被挡住。
#[tokio::test]
async fn long_im_turn_does_not_block_new_thread_or_delete() {
    let (_temp, service) = service();
    let mut b = bot("a", "");
    b.id = "b1".into();
    b.acp_session_id = Some("old-thread".into());
    service.write(&b).unwrap();
    let queue = service.queue_lock("b1");
    let _turn = queue.lock().await;
    let fresh = tokio::time::timeout(Duration::from_secs(5), service.new_thread("b1"))
        .await
        .expect("new_thread must not wait for the IM queue")
        .unwrap();
    assert!(fresh.acp_session_id.is_none());
    tokio::time::timeout(Duration::from_secs(5), service.delete("b1"))
        .await
        .expect("delete must not wait for the IM queue")
        .unwrap();
    assert!(service.get("b1").is_err());
}

#[test]
fn bot_json_tolerates_missing_optional_fields() {
    let parsed: Bot = serde_json::from_str(r#"{"id":"a","name":"n","engineId":"claude"}"#).unwrap();
    assert!(parsed.cwd.is_none());
    assert!(parsed.auto_approve_kinds.is_empty());
    assert!(!parsed.auto_created);
    // 手建 Bot 不写 autoCreated，旧版本读到的文件形状不变。
    let raw = serde_json::to_string(&parsed).unwrap();
    assert!(!raw.contains("autoCreated"));
    // 旧 bot.json 没有 petId：读进来为 None，写回也不多出这个键。
    assert!(parsed.pet_id.is_none());
    assert!(!raw.contains("petId"));
    let with_pet: Bot =
        serde_json::from_str(r#"{"id":"a","name":"n","engineId":"claude","petId":"homie"}"#)
            .unwrap();
    assert_eq!(with_pet.pet_id.as_deref(), Some("homie"));
    assert_eq!(normalized_pet_id(Some("  ".into())), None);
    assert_eq!(
        normalized_pet_id(Some(" doro ".into())).as_deref(),
        Some("doro")
    );
}

#[test]
fn origin_payload_keeps_string_origin() {
    let im = BotMessageOrigin::Im.announce_payload("hi", "p1");
    assert_eq!(im["origin"], "im");
    assert!(im.get("fromChatId").is_none());
    let chat = BotMessageOrigin::Chat {
        from_chat_id: "tab-1".into(),
    }
    .announce_payload("hi", "p2");
    assert_eq!(chat["origin"], "chat");
    assert_eq!(chat["fromChatId"], "tab-1");
    assert_eq!(chat["promptId"], "p2");
    let remote = BotMessageOrigin::Remote.announce_payload("hi", "p3");
    assert_eq!(remote["origin"], "remote");
}

#[test]
fn prompt_origin_per_message_origin() {
    assert_eq!(BotMessageOrigin::Im.as_prompt_origin(), "im");
    assert_eq!(
        BotMessageOrigin::Remote.as_prompt_origin(),
        "device:unknown"
    );
    let chat = BotMessageOrigin::Chat {
        from_chat_id: "tab-1".into(),
    };
    // 界面 `@Bot` 不是移动端来源：桌面 user_prompt 处理器忽略，气泡由 external_prompt 画。
    assert_eq!(chat.as_prompt_origin(), "chat");
}

/// 编辑器整体回写（或旧客户端）带来的远程设置不生效：只能经 update_remote_settings 改。
#[tokio::test]
async fn editor_save_cannot_change_remote_settings() {
    let (_temp, service) = service();
    let mut b = bot("a", "");
    b.remote_shared = false;
    b.remote_policy = RemotePolicy::Deny;
    service.write(&b).unwrap();
    let mut draft = b.clone();
    draft.name = "renamed".into();
    draft.remote_shared = true;
    draft.remote_policy = RemotePolicy::Full;
    draft.remote_allow_kinds = vec!["execute".into()];
    let saved = service.save(draft.clone()).await.unwrap();
    assert_eq!(saved.name, "renamed");
    assert!(!saved.remote_shared);
    assert_eq!(saved.remote_policy, RemotePolicy::Deny);
    assert!(saved.remote_allow_kinds.is_empty());

    draft.updated_at = saved.updated_at;
    let changed = service.save_remote_settings(draft).await.unwrap();
    assert!(changed.remote_shared);
    assert_eq!(changed.remote_policy, RemotePolicy::Full);
}

#[tokio::test]
async fn new_bots_cannot_start_with_unconfirmed_full_policy() {
    let (_temp, service) = service();
    let mut draft = bot("fresh", "");
    draft.id = String::new();
    draft.remote_policy = RemotePolicy::Full;
    let saved = service.save(draft).await.unwrap();
    assert_eq!(saved.remote_policy, RemotePolicy::AskOrigin);
}

#[tokio::test]
async fn cross_process_edits_are_serialized_and_cannot_restore_a_stale_policy() {
    let (temp, first) = service();
    let second = BotService::new(
        temp.path().join("bots"),
        Arc::new(AcpChatService::new_daemon(temp.path().join("agent-chats"))),
        first.app_paths.clone(),
    );
    let mut initial = bot("Test", "original");
    initial.id.clear();
    initial.remote_shared = true;
    initial.auto_approve_kinds = vec!["*".into()];
    initial.remote_policy = RemotePolicy::Full;
    let saved = first.save_from_tool(initial).await.unwrap();
    assert!(!saved.remote_shared && saved.auto_approve_kinds.is_empty());
    assert_eq!(saved.remote_policy, RemotePolicy::AskOrigin);
    let mut edit = second.get(&saved.id).unwrap();
    edit.name = "other".into();
    let guard = first.file_lock(&saved.id).unwrap();
    assert_eq!(
        second
            .save_from_tool(edit.clone())
            .await
            .unwrap_err()
            .code(),
        Some("BOT_BUSY")
    );
    assert_eq!(
        second.delete(&saved.id).await.unwrap_err().code(),
        Some("BOT_BUSY")
    );
    drop(guard);
    let mut changed = saved.clone();
    changed.remote_policy = RemotePolicy::Deny;
    first.save_remote_settings(changed).await.unwrap();
    assert_eq!(
        second.save_from_tool(edit).await.unwrap_err().code(),
        Some("BOT_CHANGED")
    );
    let reloaded = second.get(&saved.id).unwrap();
    assert_eq!(reloaded.name, "Test");
    assert_eq!(reloaded.remote_policy, RemotePolicy::Deny);
}

#[tokio::test]
async fn queued_remote_turn_is_rejected_when_the_owner_revokes_sharing() {
    let (_temp, service) = service();
    let mut original = bot("Queued", "");
    original.remote_shared = true;
    service.write(&original).unwrap();
    let admission = RemoteAdmission::capture(&original);
    admission.check(&service).unwrap();
    let mut next = original.clone();
    next.remote_policy = RemotePolicy::Deny;
    let mut next = service.save_remote_settings(next).await.unwrap();
    assert_eq!(
        admission.check(&service).unwrap_err().code(),
        Some("BOT_REMOTE_DENIED")
    );
    let refreshed = RemoteAdmission::capture(&next);
    next.remote_shared = false;
    service.save_remote_settings(next).await.unwrap();
    assert_eq!(
        refreshed.check(&service).unwrap_err().code(),
        Some("BOT_REMOTE_DENIED")
    );
}
