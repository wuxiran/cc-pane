use super::*;

#[test]
fn mcp_delivery_defaults_to_direct_and_reads_legacy_flag() {
    let old: LaunchProfileMcpPolicy = serde_json::from_str(r#"{"mode":"default"}"#).unwrap();
    assert_eq!(old.delivery, McpDelivery::Direct);
    assert!(old.include_shared_mcp);

    let legacy: LaunchProfileMcpPolicy = serde_json::from_str(r#"{"useMcpHub":true}"#).unwrap();
    assert_eq!(legacy.delivery, McpDelivery::Hub);

    // 显式 delivery 优先于旧字段
    let both: LaunchProfileMcpPolicy =
        serde_json::from_str(r#"{"useMcpHub":true,"delivery":"direct"}"#).unwrap();
    assert_eq!(both.delivery, McpDelivery::Direct);

    // 写回时只有 delivery，旧字段随之消失
    let json = serde_json::to_value(&legacy).unwrap();
    assert_eq!(json["delivery"], "hub");
    assert!(json.get("useMcpHub").is_none());
}
