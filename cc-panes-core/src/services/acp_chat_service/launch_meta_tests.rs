use super::*;

#[test]
fn launch_meta_round_trips_profile_and_keeps_engine() {
    let dir = tempfile::tempdir().unwrap();
    let service = AcpChatService::new(dir.path().join("agent-chats"));
    std::fs::create_dir_all(dir.path().join("agent-chats")).unwrap();
    let path = dir.path().join("agent-chats").join("thread-1.json");
    std::fs::write(
        &path,
        r#"{"acpSessionId":"thread-1","engineId":"codex","title":"t"}"#,
    )
    .unwrap();

    service.note_launch_profile("thread-1", Some("profile-a"));
    assert_eq!(
        service.chat_launch_meta("thread-1"),
        ChatLaunchMeta {
            engine_id: Some("codex".into()),
            launch_profile_id: Some("profile-a".into()),
        }
    );
    service.note_launch_profile("thread-1", None);
    assert_eq!(service.chat_launch_meta("thread-1").launch_profile_id, None);
    // 不存在的会话不新建 meta。
    service.note_launch_profile("missing", Some("profile-a"));
    assert!(!dir.path().join("agent-chats").join("missing.json").exists());
}
