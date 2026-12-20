use super::*;

#[test]
fn background_is_opt_in_and_round_trips_without_creating_grants() {
    let old: OrchestratorSettings = toml::from_str("host='auto'").unwrap();
    assert!(old.background.is_default());
    assert!(!toml::to_string(&old).unwrap().contains("background"));
    let selected: OrchestratorSettings = serde_json::from_value(serde_json::json!({
        "background":{"im":true,"sharedMcp":true,"heavyJobs":true,"preparedEngines":true}
    }))
    .unwrap();
    let stored = toml::to_string(&selected).unwrap();
    let restored = toml::from_str::<OrchestratorSettings>(&stored)
        .unwrap()
        .background;
    assert_eq!(restored, selected.background);
    assert!(restored.im && restored.shared_mcp && restored.heavy_jobs && restored.prepared_engines);
    assert!(!restored.acp && !restored.login_startup && !restored.remote_approval);
    let effective = restored.resolve(|key| match key {
        "CC_PANES_DAEMON_SHARED_MCP" => Some(false),
        "CC_PANES_DAEMON_BOTS" => Some(true),
        _ => None,
    });
    assert!(effective.bots && effective.im && !effective.shared_mcp);
    assert!(restored.shared_mcp && !restored.bots);
    let forced = BackgroundSettings::default().resolve(|_| Some(true));
    assert!(forced.mesh_discovery && forced.prepared_engines && forced.acp && forced.automations);
    assert!(!forced.login_startup && !forced.remote_approval);
}

#[test]
fn missing_fields_fall_back_to_defaults() {
    // 老配置文件不含这些键，反序列化必须整体回落默认而不是失败
    let parsed: OrchestratorSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(parsed.bind_mode, "auto");
    assert!(!parsed.allow_mcp_yolo_profiles);
    assert!(!parsed.follow_agent_launch);
    assert!(!parsed.lease_enforce);
    assert!(!parsed.allow_remote_callers);
    assert_eq!(parsed.host, "desktop");
    assert_eq!(
        parsed.host_mode_with_env(None),
        OrchestratorHostMode::Desktop
    );
}

#[test]
fn lease_enforce_defaults_off_and_round_trips() {
    assert!(!OrchestratorSettings::default().lease_enforce);
    let parsed: OrchestratorSettings = serde_json::from_str(r#"{"leaseEnforce":true}"#).unwrap();
    assert!(parsed.lease_enforce);
    assert!(serde_json::to_string(&parsed)
        .unwrap()
        .contains("\"leaseEnforce\":true"));
}

#[test]
fn orchestrator_host_round_trips_and_invalid_values_fall_back_to_desktop() {
    assert_eq!(
        OrchestratorSettings::default().host_mode_with_env(None),
        OrchestratorHostMode::Desktop
    );

    let auto: OrchestratorSettings = serde_json::from_str(r#"{"host":"auto"}"#).unwrap();
    assert_eq!(auto.host_mode_with_env(None), OrchestratorHostMode::Auto);
    assert_eq!(
        auto.host_mode_with_env(Some("desktop")),
        OrchestratorHostMode::Desktop
    );
    assert!(serde_json::to_string(&auto)
        .unwrap()
        .contains(r#""host":"auto""#));

    let mut bogus: OrchestratorSettings = serde_json::from_str(r#"{"host":"daemon"}"#).unwrap();
    bogus.merge_missing_defaults();
    assert_eq!(bogus.host, "desktop");
}

#[test]
fn env_overrides_the_host_setting_only_with_a_valid_value() {
    use OrchestratorHostMode::{Auto, Desktop};
    assert_eq!(resolve_orchestrator_host_mode("desktop", None), Desktop);
    assert_eq!(resolve_orchestrator_host_mode("auto", None), Auto);
    assert_eq!(
        resolve_orchestrator_host_mode("desktop", Some("auto")),
        Auto
    );
    assert_eq!(
        resolve_orchestrator_host_mode("auto", Some(" DESKTOP ")),
        Desktop
    );
    assert_eq!(resolve_orchestrator_host_mode("auto", Some("daemon")), Auto);
    assert_eq!(resolve_orchestrator_host_mode("auto", Some("")), Auto);
    assert_eq!(resolve_orchestrator_host_mode("bogus", None), Desktop);
}

#[test]
fn follow_agent_launch_defaults_off_and_round_trips() {
    assert!(!OrchestratorSettings::default().follow_agent_launch);

    let parsed: OrchestratorSettings =
        serde_json::from_str(r#"{"followAgentLaunch":true}"#).unwrap();
    assert!(parsed.follow_agent_launch);

    let json = serde_json::to_string(&parsed).unwrap();
    assert!(json.contains("followAgentLaunch"));
}

#[test]
fn invalid_bind_mode_is_repaired() {
    let mut settings = OrchestratorSettings {
        bind_mode: "nonsense".to_string(),
        ..Default::default()
    };
    settings.merge_missing_defaults();
    assert_eq!(settings.bind_mode, "auto");
}

#[test]
fn allow_remote_callers_is_camel_case_and_off_by_default() {
    assert!(!OrchestratorSettings::default().allow_remote_callers);
    let parsed: OrchestratorSettings =
        serde_json::from_value(serde_json::json!({ "allowRemoteCallers": true })).unwrap();
    assert!(parsed.allow_remote_callers);
    let json = serde_json::to_string(&parsed).unwrap();
    assert!(json.contains("\"allowRemoteCallers\":true"));
    let stored = toml::to_string(&parsed).unwrap();
    assert!(
        toml::from_str::<OrchestratorSettings>(&stored)
            .unwrap()
            .allow_remote_callers
    );
}
