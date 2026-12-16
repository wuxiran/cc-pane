use super::*;
use cc_panes_core::models::TaskDispatchRequest;
use cc_panes_core::services::TaskDispatchService;

fn envelope() -> TaskDispatchEnvelope {
    TaskDispatchService::default()
        .plan(TaskDispatchRequest {
            cli_tool: Some("claude".into()),
            project_path: "/repo".into(),
            prompt: Some("do it".into()),
            ..Default::default()
        })
        .unwrap()
        .envelope
}

fn resume_envelope() -> TaskDispatchEnvelope {
    let mut envelope = envelope();
    envelope.mode = TaskDispatchMode::Resume;
    envelope.resume_id = Some("conv-1".into());
    envelope
}

fn extensions_for(uri: &str) -> Extensions {
    let (parts, ()) = http::Request::builder()
        .uri(uri)
        .body(())
        .unwrap()
        .into_parts();
    let mut extensions = Extensions::new();
    extensions.insert(parts);
    extensions
}

#[test]
fn chat_caller_is_read_from_the_mcp_url() {
    let ext = extensions_for("/mcp?token=t&acpChatId=tab%2Dchat%201");
    assert_eq!(
        caller_chat_id_from_extensions(&ext).as_deref(),
        Some("tab-chat 1")
    );
    let ext = extensions_for("/mcp?token=t&launchId=launch-1");
    assert!(caller_chat_id_from_extensions(&ext).is_none());
    assert_eq!(
        caller_launch_id_from_extensions(&ext).as_deref(),
        Some("launch-1")
    );
    assert!(caller_chat_id_from_extensions(&extensions_for("/mcp?acpChatId=")).is_none());
}

#[test]
fn terminal_caller_becomes_the_parent_session() {
    let mut env = envelope();
    let caller = DispatchCaller {
        launch_id: Some("launch-master".into()),
        session_id: Some("pty-master".into()),
        chat_id: None,
    };
    apply_caller(&mut env, &caller, None);
    assert_eq!(env.parent_session_id.as_deref(), Some("pty-master"));
    assert_eq!(env.origin, Some(TaskDispatchOrigin::Terminal));
    assert!(env.parent_chat_id.is_none());
}

#[test]
fn terminal_caller_with_unresolved_session_is_still_terminal() {
    let mut env = envelope();
    let caller = DispatchCaller {
        launch_id: Some("launch-master".into()),
        ..Default::default()
    };
    apply_caller(&mut env, &caller, None);
    assert!(env.parent_session_id.is_none());
    assert_eq!(env.origin, Some(TaskDispatchOrigin::Terminal));
}

#[test]
fn explicit_parent_session_is_not_overridden_by_the_caller() {
    let mut env = envelope();
    env.parent_session_id = Some("pty-explicit".into());
    let caller = DispatchCaller {
        launch_id: Some("launch-relay".into()),
        session_id: Some("pty-relay".into()),
        chat_id: None,
    };
    apply_caller(&mut env, &caller, None);
    assert_eq!(env.parent_session_id.as_deref(), Some("pty-explicit"));
}

#[test]
fn agent_chat_bot_and_automation_callers_record_the_chat() {
    for (chat, origin) in [
        ("tab-chat-1", TaskDispatchOrigin::AgentChat),
        ("bot-42", TaskDispatchOrigin::Bot),
        ("auto-nightly-1700000000000", TaskDispatchOrigin::Automation),
    ] {
        let mut env = envelope();
        let caller = DispatchCaller {
            chat_id: Some(chat.into()),
            ..Default::default()
        };
        apply_caller(&mut env, &caller, None);
        assert_eq!(env.parent_chat_id.as_deref(), Some(chat));
        assert_eq!(env.origin, Some(origin));
        assert!(env.parent_session_id.is_none());
    }
}

#[test]
fn anonymous_callers_are_external_and_internal_origin_wins() {
    let mut env = envelope();
    apply_caller(&mut env, &DispatchCaller::default(), None);
    assert_eq!(env.origin, Some(TaskDispatchOrigin::External));
    assert!(!env.has_parent());

    let mut env = envelope();
    env.parent_binding_id = Some("wf".into());
    apply_caller(
        &mut env,
        &DispatchCaller::default(),
        Some(TaskDispatchOrigin::Workflow),
    );
    assert_eq!(env.origin, Some(TaskDispatchOrigin::Workflow));
}

#[test]
fn restore_without_caller_inherits_the_original_master() {
    let mut previous = envelope();
    previous.parent_session_id = Some("pty-old-master".into());
    previous.parent_tab_id = Some("tab-master".into());
    previous.parent_title = Some("WCS 主控".into());
    previous.origin = Some(TaskDispatchOrigin::Terminal);

    let mut env = resume_envelope();
    apply_caller(&mut env, &DispatchCaller::default(), None);
    let tab = apply_restore(&mut env, false, "binding-old", Some(&previous));
    assert_eq!(tab.as_deref(), Some("tab-master"));
    assert_eq!(env.restored_from_binding_id.as_deref(), Some("binding-old"));
    assert_eq!(env.parent_session_id.as_deref(), Some("pty-old-master"));
    assert_eq!(env.parent_title.as_deref(), Some("WCS 主控"));
    assert_eq!(env.origin, Some(TaskDispatchOrigin::Restore));
}

#[test]
fn restore_inherits_an_agent_chat_master() {
    let mut previous = envelope();
    previous.parent_chat_id = Some("tab-chat".into());
    previous.parent_tab_id = Some("tab-chat".into());
    let mut env = resume_envelope();
    apply_caller(&mut env, &DispatchCaller::default(), None);
    apply_restore(&mut env, false, "binding-old", Some(&previous));
    assert_eq!(env.parent_chat_id.as_deref(), Some("tab-chat"));
}

#[test]
fn restore_by_a_live_master_keeps_the_live_master() {
    let mut previous = envelope();
    previous.parent_session_id = Some("pty-old-master".into());
    let mut env = resume_envelope();
    let caller = DispatchCaller {
        launch_id: Some("launch-new".into()),
        session_id: Some("pty-new-master".into()),
        chat_id: None,
    };
    apply_caller(&mut env, &caller, None);
    let tab = apply_restore(&mut env, true, "binding-old", Some(&previous));
    assert!(tab.is_none());
    assert_eq!(env.parent_session_id.as_deref(), Some("pty-new-master"));
    assert_eq!(env.origin, Some(TaskDispatchOrigin::Terminal));
    assert_eq!(env.restored_from_binding_id.as_deref(), Some("binding-old"));
}

#[test]
fn restore_of_a_parentless_task_stays_external() {
    let previous = envelope();
    let mut env = resume_envelope();
    apply_caller(&mut env, &DispatchCaller::default(), None);
    assert!(apply_restore(&mut env, false, "binding-old", Some(&previous)).is_none());
    assert_eq!(env.origin, Some(TaskDispatchOrigin::External));
    assert!(!env.has_parent());
}

fn binding(id: &str, updated_at: &str, parent: Option<&str>) -> TaskBinding {
    let mut env = envelope();
    env.binding_id = Some(id.into());
    env.parent_session_id = parent.map(str::to_string);
    serde_json::from_value(serde_json::json!({
        "id": id, "title": id, "role": "task", "projectPath": "/repo", "cliTool": "claude",
        "status": "running", "progress": 0, "sortOrder": 0,
        "createdAt": updated_at, "updatedAt": updated_at,
        "metadata": {"dispatchEnvelope": env}
    }))
    .unwrap()
}

#[test]
fn picks_the_newest_earlier_task_preferring_one_with_a_parent() {
    let picked = pick_restored_binding(vec![
        binding(
            "old-with-parent",
            "2026-11-30T10:00:00Z",
            Some("pty-master"),
        ),
        binding("newer-without", "2026-12-01T10:00:00Z", None),
        binding(
            "mid-with-parent",
            "2026-11-30T12:00:00Z",
            Some("pty-master"),
        ),
    ])
    .unwrap();
    assert_eq!(picked.id, "mid-with-parent");
    let fallback =
        pick_restored_binding(vec![binding("only", "2026-12-01T10:00:00Z", None)]).unwrap();
    assert_eq!(fallback.id, "only");
    assert!(pick_restored_binding(Vec::new()).is_none());
}

#[test]
fn retry_carries_the_chat_parent() {
    let mut env = envelope();
    env.parent_chat_id = Some("tab-chat".into());
    env.parent_title = Some("主控".into());
    let inherited = InheritedAttribution::from_envelope(&env).unwrap();
    assert_eq!(inherited.parent_chat_id.as_deref(), Some("tab-chat"));
    assert!(InheritedAttribution::from_envelope(&envelope()).is_none());
}
