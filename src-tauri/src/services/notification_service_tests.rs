//! notification_service.rs 的单测（拆出以控制主文件行数）。

use super::*;

#[test]
fn normalize_request_trims_and_keeps_optional_fields() {
    let normalized = NotificationService::normalize_request(NotificationRequest {
        kind: " task_completed ".to_string(),
        title: "  Finished  ".to_string(),
        body: Some("  Task done  ".to_string()),
        source: Some(" cli ".to_string()),
        scope: Some(" project ".to_string()),
        dedupe_key: Some(" session:123 ".to_string()),
        group_key: Some(" group:1 ".to_string()),
        only_when_unfocused: Some(true),
        metadata: Some(serde_json::json!({ "taskId": "1" })),
        session_id: Some(" term-abc ".to_string()),
        requires_input: Some(true),
        input_placeholder: Some(" 回复 yes/no ".to_string()),
    })
    .expect("request should be valid");

    assert_eq!(normalized.kind, "task_completed");
    assert_eq!(normalized.title, "Finished");
    assert_eq!(normalized.body.as_deref(), Some("Task done"));
    assert_eq!(normalized.source.as_deref(), Some("cli"));
    assert_eq!(normalized.scope.as_deref(), Some("project"));
    assert_eq!(normalized.dedupe_key.as_deref(), Some("session:123"));
    assert_eq!(normalized.group_key.as_deref(), Some("group:1"));
    assert_eq!(normalized.only_when_unfocused, Some(true));
    assert_eq!(normalized.session_id.as_deref(), Some("term-abc"));
    assert_eq!(normalized.requires_input, Some(true));
    assert_eq!(normalized.input_placeholder.as_deref(), Some("回复 yes/no"));
}

#[test]
fn normalize_request_requires_content() {
    let result = NotificationService::normalize_request(NotificationRequest {
        kind: "custom".to_string(),
        title: "   ".to_string(),
        body: Some("   ".to_string()),
        source: None,
        scope: None,
        dedupe_key: None,
        group_key: None,
        only_when_unfocused: None,
        metadata: None,
        session_id: None,
        requires_input: None,
        input_placeholder: None,
    });
    assert!(result.is_err());
}

#[test]
fn notification_sent_payload_carries_identity_and_input_fields() {
    let metadata = serde_json::json!({ "taskBindingId": "tb-1" });
    let payload = build_notification_sent_payload(NotificationSentEvent {
        kind: "waiting_input",
        title: "Action Required",
        body: Some("body"),
        source: Some("terminal"),
        scope: Some("session"),
        dedupe_key: Some("session_waiting_input:term-1"),
        group_key: Some("g1"),
        metadata: Some(&metadata),
        session_id: Some("term-1"),
        requires_input: Some(true),
        input_placeholder: Some("回复…"),
    });

    assert!(!payload["id"].as_str().unwrap_or_default().is_empty());
    assert!(payload["timestamp"].as_u64().unwrap_or(0) > 0);
    assert_eq!(payload["sessionId"], "term-1");
    assert_eq!(payload["requiresInput"], true);
    assert_eq!(payload["inputPlaceholder"], "回复…");
    assert_eq!(payload["metadata"]["taskBindingId"], "tb-1");
}

#[test]
fn notification_sent_payload_defaults_optional_fields_to_null() {
    let payload = build_notification_sent_payload(NotificationSentEvent {
        kind: "session_exited",
        title: "Session Exited",
        session_id: Some("term-2"),
        ..Default::default()
    });
    assert_eq!(payload["sessionId"], "term-2");
    assert!(payload["requiresInput"].is_null());
    assert!(payload["metadata"].is_null());
    assert!(payload["inputPlaceholder"].is_null());
}

#[test]
fn check_dedupe_blocks_repeated_key() {
    let service = NotificationService::default();
    assert!(service.check_dedupe("session:1"));
    assert!(!service.check_dedupe("session:1"));
    assert!(service.check_dedupe("session:2"));
}

// 集成路径（trigger 打标 → 状态机 Idle 兜底查标 → 下一轮 clear 恢复）：
// trigger/notify_turn_end 需要 AppHandle，这里对同一共享 registry 走
// 与两个消费方完全相同的判定原语（mark_turn_notify_if_applicable / is_marked / clear）。
#[test]
fn turn_end_trigger_marks_registry_and_clear_restores_fallback() {
    let registry = Arc::new(TurnNotifyRegistry::new());
    let service = NotificationService::new(registry.clone());

    // trigger(turn_end + sessionId) 打标 → 桌面兜底（is_marked 命中）跳过
    service.mark_turn_notify_if_applicable("turn_end", Some("s1"));
    let mark = registry.is_marked("s1").expect("marked after rich notify");
    // 本批 IM 转发未接通，im_forwarded 恒 false → IM 兜底不跳过
    assert!(!mark.im_forwarded);

    // 未 trigger 的会话不受影响，兜底照发
    assert!(registry.is_marked("s2").is_none());

    // 下一轮（Idle→忙碌跃迁触发 clear）后兜底恢复
    registry.clear("s1");
    assert!(registry.is_marked("s1").is_none());

    // 非 turn_end kind / 缺 sessionId 都不打标
    service.mark_turn_notify_if_applicable("error", Some("s3"));
    service.mark_turn_notify_if_applicable("turn_end", None);
    assert!(registry.is_marked("s3").is_none());
}

#[test]
fn cleanup_session_clears_turn_notify_mark() {
    let registry = Arc::new(TurnNotifyRegistry::new());
    let service = NotificationService::new(registry.clone());
    service.mark_turn_notify_if_applicable("turn_end", Some("s1"));
    assert!(registry.is_marked("s1").is_some());
    service.cleanup_session("s1");
    assert!(registry.is_marked("s1").is_none());
}

#[test]
fn task_metadata_muted_only_skips_explicit_true() {
    assert!(task_metadata_muted(&Some(serde_json::json!({
        "ui": { "muted": true }
    }))));
    assert!(!task_metadata_muted(&Some(serde_json::json!({
        "ui": { "muted": false }
    }))));
    assert!(!task_metadata_muted(&Some(serde_json::json!({
        "ui": { "muted": "true" }
    }))));
    assert!(!task_metadata_muted(&None));
}
