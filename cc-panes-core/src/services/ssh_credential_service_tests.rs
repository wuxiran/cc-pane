use super::*;

struct MetadataOnlyBackend;

impl CredentialBackend for MetadataOnlyBackend {
    fn set_password(&self, _: &str, _: &str) -> Result<()> {
        anyhow::bail!("credential writes are not allowed in this fixture")
    }

    fn get_password(&self, _: &str) -> Result<Option<String>> {
        anyhow::bail!("secret access requires authorization")
    }

    fn has_password(&self, machine_id: &str) -> Result<bool> {
        Ok(matches!(machine_id, "stored" | "stored:proxy"))
    }

    fn delete_password(&self, _: &str) -> Result<()> {
        anyhow::bail!("credential deletion is not allowed in this fixture")
    }
}

#[test]
fn presence_checks_do_not_request_or_authorize_secret_access() {
    let service = SshCredentialService {
        backend: Arc::new(MetadataOnlyBackend),
        temporary_passwords: Mutex::new(HashMap::new()),
    };
    assert!(service.has_password("stored").unwrap());
    assert!(service.has_proxy_password("stored").unwrap());
    assert!(!service.has_password("missing").unwrap());
    assert!(!service.has_proxy_password("missing").unwrap());
    assert!(service.load_password("stored").is_err());
    assert!(service.load_proxy_password("stored").is_err());
}

#[test]
fn machine_listing_reports_presence_without_reading_host_or_proxy_secrets() {
    let temp = tempfile::tempdir().unwrap();
    let config_path = temp.path().join("ssh-machines.json");
    let config = serde_json::json!({"machines": [{
        "id": "stored", "name": "Fixture", "host": "example.invalid",
        "authMethod": "password", "createdAt": "", "updatedAt": "",
        "proxy": {"kind": "socks5", "host": "proxy.invalid", "port": 1080,
            "username": "fixture"}
    }]});
    std::fs::write(&config_path, config.to_string()).unwrap();
    let credentials = Arc::new(SshCredentialService {
        backend: Arc::new(MetadataOnlyBackend),
        temporary_passwords: Mutex::new(HashMap::new()),
    });
    let machines = crate::services::SshMachineService::new(config_path, credentials);
    let listed = machines.list();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].has_stored_password);
    assert!(listed[0].has_stored_proxy_password);
    let loaded = machines.get("stored").unwrap();
    assert!(loaded.has_stored_password);
    assert!(loaded.has_stored_proxy_password);
}

#[test]
fn temporary_password_is_used_for_connections_without_becoming_persistent() {
    let service = SshCredentialService::new_memory();
    service.store_temporary_password("m1", "temporary");

    assert_eq!(service.load_password("m1").unwrap(), None);
    assert_eq!(
        service.load_connection_password("m1").unwrap().as_deref(),
        Some("temporary")
    );

    service.store_password("m1", "persisted").unwrap();
    assert_eq!(
        service.load_connection_password("m1").unwrap().as_deref(),
        Some("persisted")
    );
}

/// 代理密码与主机密码必须互相隔离：同一台机器可以有两个不同的密码，
/// 删除其一个绝不能影响另一个。
#[test]
fn proxy_password_is_isolated_from_host_password() {
    let service = SshCredentialService::new_memory();
    service.store_password("m1", "host-secret").unwrap();
    service.store_proxy_password("m1", "proxy-secret").unwrap();

    assert_eq!(
        service.load_password("m1").unwrap().as_deref(),
        Some("host-secret")
    );
    assert_eq!(
        service.load_proxy_password("m1").unwrap().as_deref(),
        Some("proxy-secret")
    );
    assert!(service.has_proxy_password("m1").unwrap());

    service.delete_proxy_password("m1").unwrap();
    assert!(!service.has_proxy_password("m1").unwrap());
    assert_eq!(
        service.load_password("m1").unwrap().as_deref(),
        Some("host-secret"),
        "deleting the proxy password must not touch the host password"
    );
}

#[test]
fn temporary_proxy_password_wins_without_becoming_persistent() {
    let service = SshCredentialService::new_memory();
    service.store_temporary_proxy_password("m1", "ephemeral");

    assert_eq!(service.load_proxy_password("m1").unwrap(), None);
    assert!(
        !service.has_proxy_password("m1").unwrap(),
        "temporary proxy passwords must not be reported as stored"
    );
    assert_eq!(
        service
            .load_connection_proxy_password("m1")
            .unwrap()
            .as_deref(),
        Some("ephemeral")
    );

    // 持久化后应清掉临时值，避免过期口令继续被使用。
    service.store_proxy_password("m1", "persisted").unwrap();
    assert_eq!(
        service
            .load_connection_proxy_password("m1")
            .unwrap()
            .as_deref(),
        Some("persisted")
    );

    service.clear_temporary_proxy_password("m1");
    assert_eq!(
        service
            .load_connection_proxy_password("m1")
            .unwrap()
            .as_deref(),
        Some("persisted")
    );
}

/// 主机密码的临时值不得泄漏成代理密码（共享同一张临时表，靠键区分）。
#[test]
fn host_temporary_password_does_not_leak_into_proxy_lookup() {
    let service = SshCredentialService::new_memory();
    service.store_temporary_password("m1", "host-only");

    assert_eq!(
        service.load_connection_proxy_password("m1").unwrap(),
        None,
        "a host password must never be used as a proxy password"
    );
    assert_eq!(
        service.load_connection_password("m1").unwrap().as_deref(),
        Some("host-only")
    );
}
