use super::*;

/// 已有的 API 取值不能变。
#[test]
fn wire_format_is_unchanged_for_existing_sources() {
    let plugin = ExternalSkillSource::Plugin {
        plugin_id: "ccpanes".to_string(),
    };
    for (source, json, resolved) in [
        (
            ExternalSkillSource::Cli("claude".to_string()),
            r#"{"kind":"claude"}"#,
            "external_claude",
        ),
        (
            ExternalSkillSource::Cli("codex".to_string()),
            r#"{"kind":"codex"}"#,
            "external_codex",
        ),
        (
            plugin,
            r#"{"kind":"plugin","pluginId":"ccpanes"}"#,
            "external_plugin",
        ),
    ] {
        assert_eq!(serde_json::to_string(&source).unwrap(), json);
        assert_eq!(
            serde_json::from_str::<ExternalSkillSource>(json).unwrap(),
            source
        );
        assert_eq!(source.resolved_source(), resolved);
    }
    assert!(serde_json::from_str::<ExternalSkillSource>(r#"{"kind":"plugin"}"#).is_err());
}
