use super::CliTool;

#[test]
fn from_id_round_trips_every_variant() {
    for tool in CliTool::ALL {
        assert_eq!(
            CliTool::from_id(tool.as_id()),
            Some(*tool),
            "round trip failed for {:?}",
            tool
        );
    }
}

/// id 必须两两不同——宏不会替我们查重，两个变体写同一个 id 时
/// `from_id` 会静默只认后者，而 `as_id` 两边都返回它。
#[test]
fn ids_are_unique() {
    let mut ids: Vec<&str> = CliTool::ALL.iter().map(CliTool::as_id).collect();
    let total = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), total, "duplicate CliTool id");
}

/// 未知 id 一律 None。**不要**拿将来打算支持的 CLI 名做断言——
/// 那样等真的接进来时，这条会以「回归」的面目失败。
#[test]
fn from_id_rejects_unknown() {
    assert_eq!(CliTool::from_id("definitely-not-a-cli"), None);
    assert_eq!(CliTool::from_id(""), None);
    assert_eq!(CliTool::from_id("Claude"), None);
}

/// 已移除的 CLI id（如 glm）反序列化时必须回退到默认值 None，
/// 不能让老会话 / 老启动配置整条记录加载失败。
#[test]
fn deserialization_falls_back_to_none_for_removed_cli_ids() {
    assert_eq!(
        serde_json::from_str::<CliTool>("\"glm\"").ok(),
        Some(CliTool::None)
    );
}

/// 持久化数据形态（普通 `CliTool` 字段）对未知 id 仍然宽松，整条记录照常加载。
#[test]
fn persisted_records_with_unknown_cli_id_still_load() {
    #[derive(serde::Deserialize)]
    struct PersistedRecord {
        #[serde(default)]
        cli_tool: CliTool,
        label: String,
    }
    let record: PersistedRecord =
        serde_json::from_str(r#"{"cli_tool":"some-future-cli","label":"x"}"#).unwrap();
    assert_eq!(record.cli_tool, CliTool::None);
    assert_eq!(record.label, "x");
}
