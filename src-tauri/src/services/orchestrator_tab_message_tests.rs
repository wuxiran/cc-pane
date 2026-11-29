// message_tab / list_sessions 面板定位：tabId → 当前会话解析与排队投递。
// 由 orchestrator_service.rs 的 `mod tests` include!，共享 DirectiveTestBackend 等夹具。

fn tab_panes_json(tabs: serde_json::Value) -> String {
    serde_json::json!({
        "currentLayoutId": "layout-a",
        "layouts": [
            {"id": "layout-a", "name": "主布局", "isCurrent": true, "panes": [
                {"paneId": "pane-a", "tabs": tabs}
            ]},
        ],
    })
    .to_string()
}

fn tab_provenance(session_id: &str, tab_id: &str, created_at_ms: u64) -> cc_panes_core::models::TerminalSessionProvenance {
    cc_panes_core::models::TerminalSessionProvenance {
        session_id: session_id.to_string(),
        daemon_generation: 1,
        birth_nonce: format!("nonce-{session_id}"),
        origin_instance_id: None,
        origin_layout_id: Some("layout-a".to_string()),
        origin_tab_id: Some(tab_id.to_string()),
        origin_terminal_pane_id: None,
        project_path: "/repo".to_string(),
        runtime_kind: "local".to_string(),
        cli_tool: "claude".to_string(),
        resume_id: None,
        created_at_ms,
    }
}

fn tab_snapshot(
    sessions: &[(&str, SessionStatus)],
    provenance: Vec<cc_panes_core::models::TerminalSessionProvenance>,
) -> cc_panes_core::services::TerminalAdoptionSnapshot {
    cc_panes_core::services::TerminalAdoptionSnapshot {
        claims_supported: true,
        daemon_generation: Some(1),
        owner_instance_id: None,
        captured_at_ms: 0,
        complete: true,
        sessions: sessions
            .iter()
            .map(|(id, status)| wait_test_status(id, *status))
            .collect(),
        claims: HashMap::new(),
        provenance: provenance
            .into_iter()
            .map(|item| (item.session_id.clone(), item))
            .collect(),
    }
}

#[test]
fn tab_id_resolves_to_the_restored_session_from_the_layout_tree() {
    // 恢复后同一个 tabId 挂到了新会话；非当前布局后台存活的会话以 detached 形式给出
    let locations = tab_messaging::parse_tab_locations(&tab_panes_json(serde_json::json!([
        {"id": "tab-master", "title": "master", "contentType": "terminal",
         "sessionId": "pty-new", "sessionState": "running", "terminalSessionIds": ["pty-new"]},
        {"id": "tab-bg", "title": "后台", "contentType": "terminal",
         "sessionId": "pty-bg", "sessionState": "detached", "terminalSessionIds": ["pty-bg"]},
    ])))
    .unwrap();

    let target = tab_messaging::resolve_tab_target_from_layout(&locations, "tab-master").unwrap();
    assert_eq!(target.session_id, "pty-new");
    assert_eq!(target.title.as_deref(), Some("master"));
    assert_eq!(target.layout_name.as_deref(), Some("主布局"));
    assert_eq!(target.via, tab_messaging::TabResolvedVia::Layout);
    let detached = tab_messaging::resolve_tab_target_from_layout(&locations, "tab-bg").unwrap();
    assert_eq!(detached.session_id, "pty-bg");
}

#[test]
fn tab_id_falls_back_to_the_newest_live_provenance_session() {
    // 前端不响应：旧会话已退出、恢复后新会话仍带同一个 originTabId
    let snapshot = tab_snapshot(
        &[
            ("pty-old", SessionStatus::Exited),
            ("pty-new", SessionStatus::Idle),
            ("pty-other", SessionStatus::Idle),
        ],
        vec![
            tab_provenance("pty-old", "tab-master", 100),
            tab_provenance("pty-new", "tab-master", 200),
            tab_provenance("pty-other", "tab-other", 300),
        ],
    );
    let target =
        tab_messaging::resolve_tab_target_from_provenance(&snapshot, "tab-master").unwrap();
    assert_eq!(target.session_id, "pty-new");
    assert_eq!(target.via, tab_messaging::TabResolvedVia::Provenance);

    let missing = tab_messaging::resolve_tab_target_from_provenance(&snapshot, "tab-gone");
    assert!(missing.unwrap_err().contains("tab-gone"));
}

#[test]
fn missing_or_sessionless_tab_reports_a_clear_error() {
    let locations = tab_messaging::parse_tab_locations(&tab_panes_json(serde_json::json!([
        {"id": "tab-dead", "title": "dead", "contentType": "terminal",
         "sessionId": null, "sessionState": "restoring"},
        {"id": "tab-web", "title": "docs", "contentType": "browser", "sessionId": null},
    ])))
    .unwrap();

    let missing = tab_messaging::resolve_tab_target_from_layout(&locations, "tab-nope").unwrap_err();
    assert!(missing.contains("不存在"), "{missing}");
    let dead = tab_messaging::resolve_tab_target_from_layout(&locations, "tab-dead").unwrap_err();
    assert!(dead.contains("没有活会话") && dead.contains("restoring"), "{dead}");
    let browser = tab_messaging::resolve_tab_target_from_layout(&locations, "tab-web").unwrap_err();
    assert!(browser.contains("不是终端标签"), "{browser}");
}

#[test]
fn sender_label_prefers_the_callers_tab_then_launch_id() {
    let locations = tab_messaging::parse_tab_locations(&tab_panes_json(serde_json::json!([
        {"id": "tab-master", "title": "master", "contentType": "terminal",
         "sessionId": "pty-master", "launchId": "launch-master"},
    ])))
    .unwrap();
    assert_eq!(
        tab_messaging::sender_label(Some(&locations), Some("launch-master"), None),
        "master · tabId=tab-master"
    );
    assert_eq!(
        tab_messaging::sender_label(Some(&locations), Some("launch-x"), Some("pty-master")),
        "master · tabId=tab-master"
    );
    assert_eq!(
        tab_messaging::sender_label(None, Some("launch-x"), None),
        "launchId=launch-x"
    );
    assert_eq!(tab_messaging::sender_label(None, None, None), "MCP 调用方");
}

#[tokio::test]
async fn busy_tab_message_queues_then_flushes_without_leader_prefix() {
    let backend = Arc::new(DirectiveTestBackend::default());
    backend.set_status("pty-target", SessionStatus::Thinking);
    let runtime = directive_test_runtime(backend.clone(), directive_test_service());
    let target = tab_messaging::TabSessionTarget {
        tab_id: "tab-target".to_string(),
        session_id: "pty-target".to_string(),
        title: Some("target".to_string()),
        layout_name: None,
        project_path: Some("/repo".to_string()),
        via: tab_messaging::TabResolvedVia::Layout,
    };
    let text = tab_messaging::compose_tab_message("master · tabId=tab-master", "切到 dev/v0.13.6");
    let directive = tab_messaging::build_tab_message_directive(&target, text, true);

    assert!(matches!(
        dispatch_directive(runtime.clone(), directive, DirectiveDeliverySource::Initial).await,
        DirectiveAttempt::Queued
    ));
    assert!(backend.submits().is_empty());

    backend.set_status("pty-target", SessionStatus::Idle);
    flush_pending_directives(runtime.clone(), "pty-target".into()).await;
    assert_eq!(
        backend.submits(),
        [(
            "pty-target".to_string(),
            "[来自 master · tabId=tab-master] 切到 dev/v0.13.6".to_string()
        )]
    );
    assert!(runtime.pending_directives.lock().unwrap().is_empty());
}

#[test]
fn list_sessions_entries_gain_panel_fields_or_origin_tab_only() {
    let locations = tab_messaging::parse_tab_locations(&tab_panes_json(serde_json::json!([
        {"id": "tab-a", "title": "A", "contentType": "terminal", "projectPath": "/repo",
         "cliTool": "codex", "sessionId": "pty-a", "terminalSessionIds": ["pty-a", "pty-a2"]},
    ])))
    .unwrap();
    let index = tab_messaging::index_locations_by_session(&locations);

    // 分屏里的非活跃 leaf 也能定位到 tab
    let mut split = serde_json::json!({"sessionId": "pty-a2"});
    tab_messaging::enrich_session_json(&mut split, index.get("pty-a2").copied(), None);
    assert_eq!(split["tabId"], "tab-a");
    assert_eq!(split["tabTitle"], "A");
    assert_eq!(split["layoutName"], "主布局");
    assert_eq!(split["paneId"], "pane-a");
    assert_eq!(split["cliTool"], "codex");

    // 面板树里找不到：只给 originTabId，不冒充 tabId
    let provenance = tab_provenance("pty-orphan", "tab-closed", 1);
    let mut orphan = serde_json::json!({"sessionId": "pty-orphan"});
    tab_messaging::enrich_session_json(&mut orphan, None, Some(&provenance));
    assert!(orphan.get("tabId").is_none());
    assert_eq!(orphan["originTabId"], "tab-closed");
    assert_eq!(orphan["projectPath"], "/repo");
    assert_eq!(orphan["cliTool"], "claude");

    // 什么都拿不到：字段整体省略
    let mut bare = serde_json::json!({"sessionId": "pty-x"});
    tab_messaging::enrich_session_json(&mut bare, None, None);
    assert_eq!(bare, serde_json::json!({"sessionId": "pty-x"}));
}
