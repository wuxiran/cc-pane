use super::*;

#[test]
fn test_ai_panel_scope_falls_back_to_launch_history_for_unbound_session() {
    let db =
        Arc::new(cc_panes_core::repository::Database::new_fallback().expect("fallback database"));
    let task_binding_service = cc_panes_core::services::TaskBindingService::new(Arc::new(
        cc_panes_core::repository::TaskBindingRepository::new(db.clone()),
    ));
    let launch_history_service = LaunchHistoryService::new(Arc::new(
        cc_panes_core::repository::HistoryRepository::new(db),
    ));
    launch_history_service
        .add_with_pty_session(
            "orch-panel-test",
            "cc-book",
            r"D:\04_workspace_rust\cc-book",
            "pty-panel-test",
            "codex",
            "local",
            None,
            Some("cc-book"),
            Some(r"D:\04_workspace_rust\cc-book"),
            Some(r"D:\04_workspace_rust\cc-book"),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("insert launch history");

    let scope = resolve_ai_panel_scope_from_services(
        &task_binding_service,
        &launch_history_service,
        "pty-panel-test",
    );

    assert_eq!(scope.driver_name, "pty-panel-test");
    assert_eq!(scope.workspace_name.as_deref(), Some("cc-book"));
    assert_eq!(
        scope.project_path.as_deref(),
        Some(r"D:\04_workspace_rust\cc-book")
    );
}

#[test]
fn test_ai_panel_display_defaults_to_auto_when_caller_omits_it() {
    #[derive(Deserialize)]
    struct Wrapper {
        display: Option<AiPanelDisplay>,
    }

    let omitted: Wrapper = serde_json::from_str("{}").expect("deserialize omitted");
    assert_eq!(omitted.display.unwrap_or_default(), AiPanelDisplay::Auto);

    for (json, expected) in [
        ("\"auto\"", AiPanelDisplay::Auto),
        ("\"dialog\"", AiPanelDisplay::Dialog),
        ("\"dock\"", AiPanelDisplay::Dock),
        ("\"silent\"", AiPanelDisplay::Silent),
    ] {
        let parsed: AiPanelDisplay = serde_json::from_str(json).expect("deserialize display");
        assert_eq!(parsed, expected);
        assert_eq!(serde_json::to_string(&parsed).expect("serialize"), json);
    }
}

#[test]
fn test_ai_panel_changed_event_omits_delivery_id_when_absent() {
    let panel = AiPanel {
        panel_id: "panel-1".to_string(),
        title: "Progress".to_string(),
        format: AiPanelFormat::Markdown,
        content: "# Step 1".to_string(),
        driver_name: "Worker A".to_string(),
        updated_at: "2026-07-26T10:00:00Z".to_string(),
    };

    let with_ack = serde_json::to_value(AiPanelChangedEvent {
        operation: "open".to_string(),
        panel_id: panel.panel_id.clone(),
        panel: Some(panel.clone()),
        display: AiPanelDisplay::Dialog,
        delivery_id: Some("delivery-1".to_string()),
    })
    .expect("serialize open event");
    assert_eq!(with_ack["display"], "dialog");
    assert_eq!(with_ack["deliveryId"], "delivery-1");

    let closed = serde_json::to_value(AiPanelChangedEvent {
        operation: "close".to_string(),
        panel_id: panel.panel_id.clone(),
        panel: None,
        display: AiPanelDisplay::Auto,
        delivery_id: None,
    })
    .expect("serialize close event");
    assert!(closed.get("deliveryId").is_none());
    assert!(closed.get("panel").is_none());
}

#[test]
fn test_ai_panel_delivery_hint_never_claims_visibility_when_unconfirmed() {
    assert!(ai_panel_delivery_hint("dialog").contains("用户当前可见"));
    assert!(ai_panel_delivery_hint("dock").contains("用户当前可见"));
    assert!(ai_panel_delivery_hint("unread").contains("未展示"));
    assert!(ai_panel_delivery_hint("disabled").contains("已被用户禁用"));
    assert!(ai_panel_delivery_hint("unknown").contains("无法确认"));
    // 未知取值一律走保守分支，不能被误读成“已展示”
    assert_eq!(
        ai_panel_delivery_hint("something-new"),
        ai_panel_delivery_hint("unknown")
    );
}

#[test]
fn test_ai_panel_registry_crud_and_owner_enforcement() {
    let mut registry = AiPanelRegistry::default();
    let panel = registry
        .open(
            "session-a",
            "Worker A",
            "Progress",
            AiPanelFormat::Markdown,
            "# Step 1",
            Some("progress"),
        )
        .expect("open panel");
    assert_eq!(panel.panel_id, "progress");
    assert_eq!(panel.format, AiPanelFormat::Markdown);

    let updated = registry
        .update(
            "session-a",
            "progress",
            "<button>Approve</button>",
            Some("Decision"),
        )
        .expect("update own panel");
    assert_eq!(updated.title, "Decision");
    assert_eq!(updated.content, "<button>Approve</button>");

    let error = registry
        .update("session-b", "progress", "stolen", None)
        .expect_err("other session must not update panel");
    assert!(error.contains("其他会话"));
    assert!(registry.close("session-b", "progress").is_err());
    assert!(registry.events("session-b", "progress", None).is_err());

    let closed = registry
        .close("session-a", "progress")
        .expect("close own panel");
    assert_eq!(closed.panel_id, "progress");
    assert!(registry.list().is_empty());
}

#[test]
fn test_ai_panel_registry_enforces_panel_and_content_limits() {
    let mut registry = AiPanelRegistry::default();
    for index in 0..AI_PANELS_MAX_PER_SESSION {
        registry
            .open(
                "session-a",
                "Worker A",
                "Panel",
                AiPanelFormat::Html,
                "<p>ok</p>",
                Some(&format!("panel-{}", index)),
            )
            .expect("open within limit");
    }
    let panel_limit_error = registry
        .open(
            "session-a",
            "Worker A",
            "Panel",
            AiPanelFormat::Html,
            "<p>too many</p>",
            Some("panel-overflow"),
        )
        .expect_err("fourth panel must fail");
    assert!(panel_limit_error.contains("最多打开 3 个"));

    let oversized = "x".repeat(AI_PANEL_CONTENT_MAX_BYTES + 1);
    let content_error = registry
        .update("session-a", "panel-0", &oversized, None)
        .expect_err("oversized content must fail");
    assert!(content_error.contains("256KB"));
}

#[test]
fn test_ai_panel_claim_rechecks_owner_and_enforces_limit() {
    let mut registry = AiPanelRegistry::default();
    let historical = AiPanel {
        panel_id: "history".to_string(),
        title: "History".to_string(),
        format: AiPanelFormat::Markdown,
        content: "content".to_string(),
        driver_name: "Worker".to_string(),
        updated_at: chrono::Utc::now().to_rfc3339(),
    };

    registry
        .open(
            "session-a",
            "Worker A",
            "Live",
            AiPanelFormat::Markdown,
            "content",
            Some("history"),
        )
        .expect("live owner");
    let changed = registry
        .claim_if_owner_unchanged("session-b", None, historical.clone())
        .expect_err("a concurrently acquired owner must not be overwritten");
    assert!(changed.contains("发生变化"));

    registry.remove_any("history");
    let removed = registry
        .claim_if_owner_unchanged("session-b", Some("session-a"), historical.clone())
        .expect_err("a concurrently removed panel must not be resurrected");
    assert!(removed.contains("发生变化"));

    registry
        .open(
            "session-a",
            "Worker A",
            "Live",
            AiPanelFormat::Markdown,
            "content",
            Some("history"),
        )
        .expect("restore live owner for successful claim");

    registry
        .claim_if_owner_unchanged("session-b", Some("session-a"), historical)
        .expect("confirmed dead owner can be replaced");
    assert_eq!(registry.owner_of("history").as_deref(), Some("session-b"));

    for index in 0..(AI_PANELS_MAX_PER_SESSION - 1) {
        registry
            .open(
                "session-b",
                "Worker B",
                "Panel",
                AiPanelFormat::Markdown,
                "content",
                Some(&format!("owned-{index}")),
            )
            .expect("fill owner limit");
    }
    let overflow = AiPanel {
        panel_id: "overflow".to_string(),
        title: "Overflow".to_string(),
        format: AiPanelFormat::Markdown,
        content: "content".to_string(),
        driver_name: "Worker B".to_string(),
        updated_at: chrono::Utc::now().to_rfc3339(),
    };
    assert!(registry
        .claim_if_owner_unchanged("session-b", None, overflow)
        .expect_err("claim must share the per-session limit")
        .contains("最多打开 3 个"));
}

#[test]
fn test_ai_panel_event_ring_after_seq_and_payload_limit() {
    let mut registry = AiPanelRegistry::default();
    registry
        .open(
            "session-a",
            "Worker A",
            "Actions",
            AiPanelFormat::Html,
            "<button data-action=\"next\">Next</button>",
            Some("actions"),
        )
        .expect("open panel");

    for index in 1..=105 {
        registry
            .record_event(
                "actions",
                "select",
                Some(serde_json::json!({ "index": index })),
            )
            .expect("record event");
    }
    let events = registry
        .events("session-a", "actions", None)
        .expect("list events");
    assert_eq!(events.len(), AI_PANEL_EVENTS_MAX_ITEMS);
    assert_eq!(events.first().map(|event| event.seq), Some(6));
    assert_eq!(events.last().map(|event| event.seq), Some(105));

    let after = registry
        .events("session-a", "actions", Some(103))
        .expect("list events after sequence");
    assert_eq!(
        after.iter().map(|event| event.seq).collect::<Vec<_>>(),
        vec![104, 105]
    );

    let payload_error = registry
        .record_event(
            "actions",
            "select",
            Some(serde_json::Value::String(
                "x".repeat(AI_PANEL_EVENT_PAYLOAD_MAX_BYTES),
            )),
        )
        .expect_err("oversized payload must fail");
    assert!(payload_error.contains("4096 字节"));
}
