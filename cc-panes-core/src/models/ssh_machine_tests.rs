use super::*;

/// 旧版（无 proxy / jumpHost）JSON 必须能原样解析，保证升级不丢配置。
#[test]
fn deserializes_legacy_machine_without_route_fields() {
    let legacy = r#"{
            "id": "m1",
            "name": "legacy",
            "host": "example.com",
            "port": 22,
            "authMethod": "key",
            "identityFile": "~/.ssh/id_ed25519",
            "tags": ["prod"],
            "hasStoredPassword": true,
            "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-01T00:00:00Z"
        }"#;

    let machine: SshMachine = serde_json::from_str(legacy).expect("legacy json parses");

    assert!(machine.proxy.is_none());
    assert!(machine.jump_host.is_none());
    assert!(!machine.has_stored_proxy_password);
    assert!(machine.has_stored_password);
    assert!(!machine.uses_routed_connection());
}

/// 直连机器序列化后不应出现 proxy / jumpHost 字段（保持文件干净）。
#[test]
fn direct_connection_machine_omits_route_fields() {
    let legacy = r#"{
            "id": "m1",
            "name": "direct",
            "host": "example.com",
            "authMethod": "key",
            "tags": [],
            "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-01T00:00:00Z"
        }"#;
    let machine: SshMachine = serde_json::from_str(legacy).expect("legacy json parses");
    let serialized = serde_json::to_string(&machine).expect("serializes");

    assert!(!serialized.contains("proxy"));
    assert!(!serialized.contains("jumpHost"));
    assert_eq!(machine.port, 22, "port defaults to 22 when absent");
}

#[test]
fn parses_proxy_and_jump_host_roundtrip() {
    let json = r#"{
            "id": "m2",
            "name": "routed",
            "host": "10.0.0.5",
            "authMethod": "key",
            "tags": [],
            "proxy": { "kind": "socks5", "host": "127.0.0.1", "port": 1080, "username": "u" },
            "jumpHost": { "machineId": "jump-1" },
            "hasStoredProxyPassword": true,
            "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-01T00:00:00Z"
        }"#;

    let machine: SshMachine = serde_json::from_str(json).expect("parses");
    let proxy = machine.proxy.clone().expect("proxy present");
    assert_eq!(proxy.kind, SshProxyKind::Socks5);
    assert_eq!(proxy.kind.as_str(), "socks5");
    assert!(proxy.requires_credentials());
    assert!(machine.uses_routed_connection());
    assert!(machine.has_stored_proxy_password);

    let jump = machine.jump_host.clone().expect("jump present");
    assert!(jump.uses_machine_reference());
    assert_eq!(jump.machine_id.as_deref(), Some("jump-1"));
    assert_eq!(jump.port, 22, "jump port defaults to 22");

    let reserialized = serde_json::to_string(&machine).expect("serializes");
    let reparsed: SshMachine = serde_json::from_str(&reserialized).expect("reparses");
    assert_eq!(reparsed.proxy, machine.proxy);
    assert_eq!(reparsed.jump_host, machine.jump_host);
}

#[test]
fn inline_jump_host_without_username_needs_no_proxy_credentials() {
    let json = r#"{
            "id": "m3",
            "name": "http-proxy",
            "host": "example.org",
            "authMethod": "agent",
            "tags": [],
            "proxy": { "kind": "http", "host": "proxy.corp", "port": 3128 },
            "jumpHost": { "host": "bastion", "port": 2222, "user": "ops" },
            "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-01T00:00:00Z"
        }"#;

    let machine: SshMachine = serde_json::from_str(json).expect("parses");
    let proxy = machine.proxy.clone().expect("proxy present");
    assert_eq!(proxy.kind, SshProxyKind::Http);
    assert!(
        !proxy.requires_credentials(),
        "proxy without username must not demand a keyring password"
    );

    let jump = machine.jump_host.expect("jump present");
    assert!(!jump.uses_machine_reference());
    assert_eq!(jump.host.as_deref(), Some("bastion"));
    assert_eq!(jump.port, 2222);
}

#[test]
fn upsert_request_defaults_new_proxy_fields_to_off() {
    let legacy_request = r#"{
            "machine": {
                "id": "m1",
                "name": "n",
                "host": "h",
                "authMethod": "key",
                "tags": [],
                "createdAt": "2026-01-01T00:00:00Z",
                "updatedAt": "2026-01-01T00:00:00Z"
            },
            "rememberPassword": false,
            "clearStoredPassword": false
        }"#;

    let request: SshMachineUpsertRequest =
        serde_json::from_str(legacy_request).expect("legacy request parses");

    assert!(!request.remember_proxy_password);
    assert!(!request.clear_stored_proxy_password);
    assert!(request.proxy_password_input.is_none());
}
