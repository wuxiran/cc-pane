use super::*;
use crate::utils::orchestrator_manifest::{read_active_endpoint, read_endpoint};

fn manifest(pid: u32, started_at: u64) -> Value {
    serde_json::json!({"pid":pid,"startedAt":started_at,"mcpServers":{"ccpanes":{
        "url":"http://127.0.0.1:47821/mcp", "headers":{"Authorization":"Bearer test-token"}}}})
}

#[test]
fn retirement_keeps_credentials_but_disables_discovery_until_republished() {
    let dir = tempfile::tempdir().unwrap();
    publish(dir.path(), manifest(1, 10)).unwrap();
    assert!(read_active_endpoint(dir.path()).is_some());
    assert!(retire(dir.path(), 1, 10).unwrap());
    assert!(read_active_endpoint(dir.path()).is_none());
    assert_eq!(read_endpoint(dir.path()).unwrap().1, "test-token");
    publish(dir.path(), manifest(2, 20)).unwrap();
    assert!(read_active_endpoint(dir.path()).is_some());
}

#[test]
fn an_old_process_cannot_retire_a_new_instance_or_reused_pid() {
    let dir = tempfile::tempdir().unwrap();
    publish(dir.path(), manifest(2, 20)).unwrap();
    assert!(!retire(dir.path(), 1, 10).unwrap());
    assert!(!retire(dir.path(), 2, 10).unwrap());
    assert!(read_active_endpoint(dir.path()).is_some());
}

#[test]
fn late_rotation_does_not_change_a_new_or_retired_manifest() {
    let dir = tempfile::tempdir().unwrap();
    publish(dir.path(), manifest(7, 11)).unwrap();
    assert!(!rotate_token_for_owner(dir.path(), "stale", Some((7, 10))).unwrap());
    assert!(!rotate_token_for_owner(dir.path(), "foreign", Some((8, 11))).unwrap());
    assert_eq!(read_endpoint(dir.path()).unwrap().1, "test-token");
    assert!(rotate_token_for_owner(dir.path(), "rotated", Some((7, 11))).unwrap());
    retire(dir.path(), 7, 11).unwrap();
    assert!(!rotate_token_for_owner(dir.path(), "late", Some((7, 11))).unwrap());
    assert_eq!(read_endpoint(dir.path()).unwrap().1, "rotated");
}

#[test]
fn rotate_token_rewrites_url_and_header_and_keeps_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let mut value = manifest(1, 10);
    value["mcpServers"]["ccpanes"]["url"] =
        Value::String("http://127.0.0.1:47821/mcp?token=test-token".into());
    publish(dir.path(), value).unwrap();
    assert!(retire(dir.path(), 1, 10).unwrap());
    assert!(rotate_token(dir.path(), "new-token").unwrap());
    assert_eq!(
        read_endpoint(dir.path()).unwrap(),
        (47821, "new-token".into())
    );
    // 已停止的 manifest 仍是停止态：改令牌不等于重新发布
    assert!(read_active_endpoint(dir.path()).is_none());
    let raw = std::fs::read_to_string(dir.path().join(ORCHESTRATOR_MANIFEST_FILE)).unwrap();
    assert!(raw.contains("token=new-token") && !raw.contains("test-token"));
    assert_eq!(
        serde_json::from_str::<Value>(&raw).unwrap()["pid"].as_u64(),
        Some(1)
    );
}

#[test]
fn rotate_token_without_manifest_is_a_noop() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!rotate_token(dir.path(), "x").unwrap());
    assert!(!dir.path().join(ORCHESTRATOR_MANIFEST_FILE).exists());
}

#[test]
fn missing_manifest_is_not_created_by_retirement() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!retire(dir.path(), 1, 10).unwrap());
    assert!(!dir.path().join(ORCHESTRATOR_MANIFEST_FILE).exists());
}
