use super::*;
use crate::models::ssh_machine::{SshProxyConfig, SshProxyKind};
use tempfile::tempdir;

fn fixture_machine(id: &str, auth_method: AuthMethod) -> SshMachine {
    SshMachine {
        id: id.to_string(),
        name: format!("machine-{}", id),
        host: "devbox.local".to_string(),
        port: 22,
        user: Some("dev".to_string()),
        auth_method,
        identity_file: None,
        description: Some("notes".to_string()),
        default_path: Some("~/projects".to_string()),
        tags: vec!["prod".to_string()],
        proxy: None,
        jump_host: None,
        has_stored_password: false,
        has_stored_proxy_password: false,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    }
}

fn fixture_request(machine: SshMachine) -> SshMachineUpsertRequest {
    SshMachineUpsertRequest {
        machine,
        remember_password: false,
        password_input: None,
        clear_stored_password: false,
        remember_proxy_password: false,
        proxy_password_input: None,
        clear_stored_proxy_password: false,
    }
}

/// docs/123 K4：跟随磁盘的实例（daemon 宿主）看得到另一个实例（桌面）写进文件的改动；
/// 不跟随的实例（桌面默认）照旧只看自己的内存副本。
#[test]
fn a_disk_following_instance_sees_another_writer_and_keeps_the_last_good_config() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("ssh-machines.json");
    let desktop = SshMachineService::new_with_memory_credentials(path.clone());
    let following = SshMachineService::new_with_memory_credentials(path.clone())
        .following_disk(std::time::Duration::ZERO);
    let plain = SshMachineService::new_with_memory_credentials(path.clone());
    desktop
        .add(fixture_request(fixture_machine("m1", AuthMethod::Key)))
        .expect("add");
    assert_eq!(following.list().len(), 1, "the follower re-reads the file");
    assert!(following.get("m1").is_some());
    assert!(
        plain.list().is_empty(),
        "a plain instance keeps its own copy"
    );
    std::fs::write(&path, "{not json").expect("corrupt");
    assert_eq!(
        following.list().len(),
        1,
        "a file that fails to parse keeps the last good config"
    );
}

#[test]
fn add_hydrates_has_stored_password_and_keeps_secret_out_of_file() {
    let dir = tempdir().expect("tempdir");
    let service =
        SshMachineService::new_with_memory_credentials(dir.path().join("ssh-machines.json"));

    let mut request = fixture_request(fixture_machine("m1", AuthMethod::Password));
    request.remember_password = true;
    request.password_input = Some("secret".to_string());

    let saved = service.add(request).expect("add machine");
    assert!(saved.has_stored_password);

    let content =
        std::fs::read_to_string(dir.path().join("ssh-machines.json")).expect("config file");
    assert!(content.contains("\"description\": \"notes\""));
    assert!(!content.contains("secret"));
    assert!(!content.contains("hasStoredPassword"));
}

#[test]
fn hydrated_flag_reaches_serialized_response() {
    // 回归：has_stored_password 曾因 skip_serializing 从不进 JSON，
    // 前端拿不到 hasStoredPassword，导致每次重启都弹密码框。
    let dir = tempdir().expect("tempdir");
    let service =
        SshMachineService::new_with_memory_credentials(dir.path().join("ssh-machines.json"));

    let mut request = fixture_request(fixture_machine("m1", AuthMethod::Password));
    request.remember_password = true;
    request.password_input = Some("secret".to_string());
    let saved = service.add(request).expect("add machine");

    let json = serde_json::to_string(&saved).expect("serialize response");
    assert!(json.contains("\"hasStoredPassword\":true"));

    let untrusted = fixture_machine("m2", AuthMethod::Key);
    let missing = serde_json::to_string(&untrusted).expect("serialize key machine");
    assert!(!missing.contains("hasStoredPassword"));
}

#[test]
fn add_key_machine_does_not_touch_credentials() {
    let dir = tempdir().expect("tempdir");
    let service =
        SshMachineService::new_with_memory_credentials(dir.path().join("ssh-machines.json"));

    let saved = service
        .add(fixture_request(fixture_machine("m1", AuthMethod::Key)))
        .expect("add key machine");

    assert!(!saved.has_stored_password);
    assert!(!service
        .credential_service
        .has_password("m1")
        .expect("credential lookup"));
}

#[test]
fn update_can_clear_stored_password() {
    let dir = tempdir().expect("tempdir");
    let service =
        SshMachineService::new_with_memory_credentials(dir.path().join("ssh-machines.json"));

    let mut add_request = fixture_request(fixture_machine("m1", AuthMethod::Password));
    add_request.remember_password = true;
    add_request.password_input = Some("secret".to_string());
    service.add(add_request).expect("seed machine");

    let mut update_request = fixture_request(fixture_machine("m1", AuthMethod::Password));
    update_request.clear_stored_password = true;
    let updated = service.update(update_request).expect("update machine");
    assert!(!updated.has_stored_password);
}

#[test]
fn remove_deletes_stored_password() {
    let dir = tempdir().expect("tempdir");
    let service =
        SshMachineService::new_with_memory_credentials(dir.path().join("ssh-machines.json"));

    let mut add_request = fixture_request(fixture_machine("m1", AuthMethod::Password));
    add_request.remember_password = true;
    add_request.password_input = Some("secret".to_string());
    service.add(add_request).expect("seed machine");

    service.remove("m1").expect("remove machine");
    assert!(!service
        .credential_service
        .has_password("m1")
        .expect("credential lookup"));
}

fn fixture_proxy(username: Option<&str>) -> SshProxyConfig {
    SshProxyConfig {
        kind: SshProxyKind::Socks5,
        host: "proxy.local".to_string(),
        port: 1080,
        username: username.map(str::to_string),
    }
}

#[test]
fn add_stores_proxy_password_separately_and_hydrates_flag() {
    let dir = tempdir().expect("tempdir");
    let service =
        SshMachineService::new_with_memory_credentials(dir.path().join("ssh-machines.json"));

    let mut machine = fixture_machine("m1", AuthMethod::Key);
    machine.proxy = Some(fixture_proxy(Some("proxyuser")));
    let mut request = fixture_request(machine);
    request.remember_proxy_password = true;
    request.proxy_password_input = Some("proxy-secret".to_string());

    let saved = service.add(request).expect("add proxied machine");
    assert!(
        saved.has_stored_proxy_password,
        "a key-auth machine can still carry a proxy password"
    );
    // 代理密码不能污染 SSH 登录密码字段，也不能落盘。
    assert!(!saved.has_stored_password);
    let content =
        std::fs::read_to_string(dir.path().join("ssh-machines.json")).expect("config file");
    assert!(!content.contains("proxy-secret"));
}

#[test]
fn anonymous_proxy_does_not_store_or_flag_a_password() {
    let dir = tempdir().expect("tempdir");
    let service =
        SshMachineService::new_with_memory_credentials(dir.path().join("ssh-machines.json"));

    let mut machine = fixture_machine("m1", AuthMethod::Key);
    machine.proxy = Some(fixture_proxy(None));
    let mut request = fixture_request(machine);
    request.remember_proxy_password = true;
    request.proxy_password_input = Some("ignored".to_string());

    let saved = service.add(request).expect("add anonymous proxy machine");
    assert!(
        !saved.has_stored_proxy_password,
        "an anonymous proxy must not be shown as having a stored password"
    );
    assert!(!service
        .credential_service
        .has_proxy_password("m1")
        .expect("credential lookup"));
}

#[test]
fn removing_proxy_clears_stored_proxy_password() {
    let dir = tempdir().expect("tempdir");
    let service =
        SshMachineService::new_with_memory_credentials(dir.path().join("ssh-machines.json"));

    let mut machine = fixture_machine("m1", AuthMethod::Key);
    machine.proxy = Some(fixture_proxy(Some("proxyuser")));
    let mut add_request = fixture_request(machine);
    add_request.remember_proxy_password = true;
    add_request.proxy_password_input = Some("proxy-secret".to_string());
    service.add(add_request).expect("seed proxied machine");

    // 去掉代理后更新：已存凭据应被清理，避免孤儿 secret 残留 keyring。
    let cleared = fixture_machine("m1", AuthMethod::Key);
    let update_request = fixture_request(cleared);
    let updated = service
        .update(update_request)
        .expect("update without proxy");
    assert!(!updated.has_stored_proxy_password);
    assert!(!service
        .credential_service
        .has_proxy_password("m1")
        .expect("credential lookup"));
}

#[test]
fn remove_deletes_proxy_password() {
    let dir = tempdir().expect("tempdir");
    let service =
        SshMachineService::new_with_memory_credentials(dir.path().join("ssh-machines.json"));

    let mut machine = fixture_machine("m1", AuthMethod::Key);
    machine.proxy = Some(fixture_proxy(Some("proxyuser")));
    let mut add_request = fixture_request(machine);
    add_request.remember_proxy_password = true;
    add_request.proxy_password_input = Some("proxy-secret".to_string());
    service.add(add_request).expect("seed proxied machine");

    service.remove("m1").expect("remove machine");
    assert!(!service
        .credential_service
        .has_proxy_password("m1")
        .expect("credential lookup"));
}

#[test]
fn remembering_proxy_password_without_a_value_is_rejected() {
    let dir = tempdir().expect("tempdir");
    let service =
        SshMachineService::new_with_memory_credentials(dir.path().join("ssh-machines.json"));

    let mut machine = fixture_machine("m1", AuthMethod::Key);
    machine.proxy = Some(fixture_proxy(Some("proxyuser")));
    let mut request = fixture_request(machine);
    request.remember_proxy_password = true;
    // 没有新密码，也没有已存密码：必须拒绝，而不是静默存空。
    assert!(service.add(request).is_err());
}
