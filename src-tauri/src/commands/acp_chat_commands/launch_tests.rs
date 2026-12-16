use super::*;

fn engine(id: &str, args: &[&str]) -> ResolvedEngine {
    ResolvedEngine {
        id: id.into(),
        label: id.into(),
        executable: "codex".into(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        requirement: String::new(),
        env: Vec::new(),
    }
}

#[test]
fn new_codex_session_prefers_native_app_server() {
    assert_eq!(plan_codex_route(RouteInput::default()), CodexRoute::Native);
}

#[test]
fn old_acp_codex_session_resumes_through_acp_even_from_unified_entry() {
    // 旧 id `codex` 的会话（或自动降级产生的会话）续接时绝不改走原生。
    let route = plan_codex_route(RouteInput {
        resume_engine: Some(CODEX_ACP_ENGINE),
        ..Default::default()
    });
    assert_eq!(route, CodexRoute::Acp(None));
}

#[test]
fn native_session_keeps_app_server_even_when_acp_is_forced() {
    let route = plan_codex_route(RouteInput {
        resume_engine: Some(CODEX_ENGINE),
        force_acp: true,
        ..Default::default()
    });
    assert_eq!(route, CodexRoute::Native);
}

#[test]
fn force_acp_applies_to_new_sessions_without_notice() {
    let route = plan_codex_route(RouteInput {
        force_acp: true,
        ..Default::default()
    });
    assert_eq!(route, CodexRoute::Acp(None));
}

#[test]
fn cached_unsupported_binary_and_remote_fall_back_with_notice() {
    let cached = plan_codex_route(RouteInput {
        known_unsupported: true,
        ..Default::default()
    });
    assert_eq!(cached, CodexRoute::Acp(Some(FallbackReason::Unsupported)));
    let remote = plan_codex_route(RouteInput {
        remote: true,
        ..Default::default()
    });
    assert_eq!(remote, CodexRoute::Acp(Some(FallbackReason::Remote)));
}

#[test]
fn only_spawn_and_initialize_failures_trigger_fallback() {
    for code in [
        "CODEX_APP_SERVER_EXECUTABLE",
        "CODEX_APP_SERVER_SPAWN",
        "CODEX_APP_SERVER_CLOSED",
        "CODEX_APP_SERVER_TIMEOUT",
        "CODEX_APP_SERVER_RPC_ERROR",
    ] {
        assert!(
            is_app_server_unavailable(&AppError::coded(code, "x")),
            "{code}"
        );
    }
    for code in ["CODEX_NATIVE_START_FAILED", "CODEX_APP_SERVER_CONFIG"] {
        assert!(
            !is_app_server_unavailable(&AppError::coded(code, "x")),
            "{code}"
        );
    }
    assert!(!is_app_server_unavailable(&AppError::from("plain")));
}

#[test]
fn capability_cache_is_keyed_by_binary_identity_and_ignores_transient_errors() {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("codex");
    std::fs::write(&binary, "v1").unwrap();
    let identity = binary_identity(&binary);
    assert!(!known_unsupported(identity.as_ref()));
    remember_outcome(
        identity.as_ref(),
        Some(&AppError::coded("CODEX_APP_SERVER_TIMEOUT", "slow")),
    );
    assert!(
        !known_unsupported(identity.as_ref()),
        "timeouts are not cached"
    );
    remember_outcome(
        identity.as_ref(),
        Some(&AppError::coded("CODEX_APP_SERVER_CLOSED", "no subcommand")),
    );
    assert!(known_unsupported(identity.as_ref()));
    // 升级（内容 / 大小变化）= 新身份，重新探测。
    std::fs::write(&binary, "version two").unwrap();
    assert!(!known_unsupported(binary_identity(&binary).as_ref()));
    remember_outcome(identity.as_ref(), None);
    assert!(!known_unsupported(identity.as_ref()));
}

#[test]
fn overlay_goes_before_app_server_subcommand_and_into_codex_config_for_acp() {
    let overlay = AgentChatLaunchOverlay {
        codex_config: vec![
            "model_provider=\"ccpanes_relay\"".into(),
            "model=\"gpt-5\"".into(),
        ],
        env: vec![("CODEX_HOME".into(), "/accounts/a".into())],
        env_remove: vec!["OPENAI_API_KEY".into()],
        ..Default::default()
    };
    let mut native = engine(CODEX_ENGINE, &["app-server", "--listen", "stdio://"]);
    let removed = apply_overlay(&mut native, &overlay);
    assert_eq!(
        native.args,
        vec![
            "-c",
            "model_provider=\"ccpanes_relay\"",
            "-c",
            "model=\"gpt-5\"",
            "app-server",
            "--listen",
            "stdio://"
        ]
    );
    assert_eq!(removed, vec!["OPENAI_API_KEY".to_string()]);
    assert!(native
        .env
        .contains(&("CODEX_HOME".into(), "/accounts/a".into())));

    let mut acp = engine(
        CODEX_ACP_ENGINE,
        &["-y", "@agentclientprotocol/codex-acp@2.2.2"],
    );
    apply_overlay(&mut acp, &overlay);
    assert_eq!(acp.args, vec!["-y", "@agentclientprotocol/codex-acp@2.2.2"]);
    let config = acp
        .env
        .iter()
        .find(|(key, _)| key == "CODEX_CONFIG")
        .map(|(_, value)| serde_json::from_str::<Value>(value).unwrap())
        .unwrap();
    assert_eq!(config["model_provider"], "ccpanes_relay");
    assert_eq!(config["model"], "gpt-5");
}

#[test]
fn profile_follows_explicit_choice_then_resumed_session() {
    assert_eq!(
        effective_profile_id(Some("p1"), Some("p0")),
        Some("p1".into())
    );
    assert_eq!(effective_profile_id(Some(""), Some("p0")), None);
    assert_eq!(effective_profile_id(None, Some("p0")), Some("p0".into()));
    assert_eq!(effective_profile_id(None, None), None);
}

#[test]
fn both_codex_ids_stay_resolvable_but_only_one_is_listed() {
    // 旧 `codex` 会话（最近会话 / 重启 / 换引擎历史 / Automations）按 id 启动必须仍然命中内置条目。
    let ids: Vec<&str> = super::super::built_in_engine_ids().collect();
    assert!(ids.contains(&CODEX_ENGINE));
    assert!(ids.contains(&CODEX_ACP_ENGINE));
    let listed: Vec<&str> = ids.into_iter().filter(|id| !is_hidden_engine(id)).collect();
    assert_eq!(
        listed.iter().filter(|id| id.starts_with("codex")).count(),
        1
    );
}

#[test]
fn only_codex_and_claude_take_launch_profiles() {
    assert_eq!(launch_profile_cli(CODEX_ENGINE), Some(CliTool::Codex));
    assert_eq!(launch_profile_cli(CODEX_ACP_ENGINE), Some(CliTool::Codex));
    assert_eq!(launch_profile_cli("claude"), Some(CliTool::Claude));
    assert_eq!(launch_profile_cli("gemini"), None);
    assert!(is_hidden_engine(CODEX_ACP_ENGINE));
    assert!(!is_hidden_engine(CODEX_ENGINE));
}
