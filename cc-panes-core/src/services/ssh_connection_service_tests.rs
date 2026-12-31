use super::*;
use crate::models::SshProxyKind;

fn info(auth_method: Option<AuthMethod>) -> SshConnectionInfo {
    SshConnectionInfo {
        host: "server.example.com".to_string(),
        port: 22,
        user: Some("dev".to_string()),
        remote_path: "/srv/app".to_string(),
        identity_file: None,
        machine_id: None,
        auth_method,
    }
}

#[test]
fn embedded_terminal_requires_resolvable_authentication() {
    assert!(!SshConnectionService::supports_embedded_terminal(&info(
        None
    )));

    let mut password = info(Some(AuthMethod::Password));
    assert!(!SshConnectionService::supports_embedded_terminal(&password));
    password.machine_id = Some("machine-1".to_string());
    assert!(SshConnectionService::supports_embedded_terminal(&password));

    let mut key = info(Some(AuthMethod::Key));
    assert!(!SshConnectionService::supports_embedded_terminal(&key));
    key.identity_file = Some("~/.ssh/id_ed25519".to_string());
    assert!(SshConnectionService::supports_embedded_terminal(&key));

    assert!(SshConnectionService::supports_embedded_terminal(&info(
        Some(AuthMethod::Agent,)
    )));
}

#[test]
fn password_terminal_requires_a_available_connection_password() {
    let credentials = Arc::new(SshCredentialService::new_memory());
    let service = SshConnectionService::new(credentials.clone(), PathBuf::from("known-hosts"));
    let mut password = info(Some(AuthMethod::Password));
    password.machine_id = Some("machine-1".to_string());
    assert!(!service.can_use_embedded_terminal(&password));

    credentials.store_temporary_password("machine-1", "secret");
    assert!(service.can_use_embedded_terminal(&password));
}

#[test]
fn passwords_another_process_cannot_read_are_named_by_machine() {
    let dir = tempfile::tempdir().expect("temp dir");
    let machine = |id: &str, extra: &str| -> SshMachine {
        serde_json::from_str(&format!(
            r#"{{"id":"{id}","name":"{id}-name","host":"h","createdAt":"","updatedAt":""{extra}}}"#
        ))
        .expect("machine")
    };
    let password = machine("pw", r#","authMethod":"password""#);
    std::fs::write(
        dir.path().join(MACHINES_FILE_NAME),
        format!(
            r#"{{"machines":[{}]}}"#,
            serde_json::to_string(&password).expect("json")
        ),
    )
    .expect("machine list");
    let credentials = Arc::new(SshCredentialService::new_memory());
    let service = SshConnectionService::new(credentials.clone(), dir.path().join("known-hosts"));
    let missing = |machine: &SshMachine| service.machine_without_saved_password(machine);

    assert_eq!(missing(&machine("key", "")), None);
    assert_eq!(missing(&machine("agent", r#","authMethod":"agent""#)), None);
    let via_jump = machine("inner", r#","jumpHost":{"machineId":"pw"}"#);
    let via_proxy = machine(
        "proxied",
        r#","proxy":{"kind":"socks5","host":"p","port":1080,"username":"u"}"#,
    );
    // 临时密码只在本进程内存里
    credentials.store_temporary_password("pw", "secret");
    assert_eq!(missing(&password).as_deref(), Some("pw-name"));
    assert_eq!(missing(&via_jump).as_deref(), Some("pw-name"));
    assert_eq!(missing(&via_proxy).as_deref(), Some("proxied-name"));

    credentials.store_password("pw", "secret").expect("store");
    credentials
        .store_proxy_password("proxied", "secret")
        .expect("store");
    assert_eq!(missing(&password), None);
    assert_eq!(missing(&via_jump), None);
    assert_eq!(missing(&via_proxy), None);
}

#[test]
fn known_hosts_persist_failure_does_not_propagate() {
    // 目标路径是一个已存在的目录时 write_file 必然失败；
    // persist_known_hosts 只允许告警，不允许把失败抛回连接流程。
    let dir = std::env::temp_dir().join(format!("cc-panes-kh-dir-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    let credentials = Arc::new(SshCredentialService::new_memory());
    let service = SshConnectionService::new(credentials, dir.clone());

    let session = Session::new().expect("create ssh session");
    let known_hosts = session.known_hosts().expect("create known-hosts store");
    service.persist_known_hosts(&known_hosts);

    fs::remove_dir(&dir).expect("cleanup temp dir");
}

/// 在临时目录里放一份 `ssh-machines.json`，known-hosts 指向同目录，
/// 这样 `machines_path` 能被正确推导出来。
fn service_with_machines(tag: &str, machines_json: &str) -> (SshConnectionService, PathBuf) {
    let dir = std::env::temp_dir().join(format!("cc-panes-route-{tag}-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    let machines_path = dir.join(MACHINES_FILE_NAME);
    fs::write(&machines_path, machines_json).expect("write machines");
    let credentials = Arc::new(SshCredentialService::new_memory());
    let service = SshConnectionService::new(credentials, dir.join("ssh-known-hosts"));
    (service, dir)
}

fn machine_json(id: &str, host: &str) -> String {
    format!(
        r#"{{"id":"{id}","name":"{id}","host":"{host}","port":22,"authMethod":"agent","createdAt":"2024-01-01T00:00:00Z","updatedAt":"2024-01-01T00:00:00Z"}}"#
    )
}

#[test]
fn routed_machine_forces_embedded_terminal_even_without_password() {
    // 配了代理的机器没有可用密码时，仍必须强制内嵌：系统 ssh 回退会
    // 静默绕过代理直连目标。这是安全相关的正确性，不是体验问题。
    let proxy_json = r#"{"machines":[{"id":"m1","name":"m1","host":"target.example","port":22,"authMethod":"password","proxy":{"kind":"socks5","host":"proxy.example","port":1080},"createdAt":"2024-01-01T00:00:00Z","updatedAt":"2024-01-01T00:00:00Z"}]}"#;
    let (service, dir) = service_with_machines("routed-proxy", proxy_json);
    let mut routed = info(Some(AuthMethod::Password));
    routed.machine_id = Some("m1".to_string());
    assert!(
        service.can_use_embedded_terminal(&routed),
        "a proxied machine must never fall back to system ssh"
    );

    // 跳板同理。
    let jump_json = r#"{"machines":[{"id":"m2","name":"m2","host":"target.example","port":22,"authMethod":"password","jumpHost":{"host":"jump.example","port":22},"createdAt":"2024-01-01T00:00:00Z","updatedAt":"2024-01-01T00:00:00Z"}]}"#;
    let (service2, dir2) = service_with_machines("routed-jump", jump_json);
    let mut jump = info(Some(AuthMethod::Password));
    jump.machine_id = Some("m2".to_string());
    assert!(service2.can_use_embedded_terminal(&jump));

    // 直连机器维持原行为：无密码时不强制内嵌。
    let direct_json = format!(
        r#"{{"machines":[{}]}}"#,
        machine_json("m3", "direct.example")
    );
    let (service3, _) = service_with_machines("direct", &direct_json);
    let mut direct = info(Some(AuthMethod::Password));
    direct.machine_id = Some("m3".to_string());
    assert!(!service3.can_use_embedded_terminal(&direct));

    fs::remove_dir_all(&dir).ok();
    fs::remove_dir_all(&dir2).ok();
}

#[test]
fn corrupt_machine_list_fails_closed_to_embedded() {
    // 清单损坏时无法判定路由，必须强制内嵌而不是静默直连绕过代理。
    let (service, dir) = service_with_machines("corrupt", "{not valid json");
    let mut password = info(Some(AuthMethod::Password));
    password.machine_id = Some("m1".to_string());
    assert!(
        service.can_use_embedded_terminal(&password),
        "an unreadable route config must fail closed, not fall back to system ssh"
    );
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn missing_machine_list_keeps_legacy_direct_behavior() {
    // 清单不存在（从没保存过机器）时，旧密码机器仍按原规则判定，
    // 不能因为新增了路由查找就改变升级前的行为。
    let dir = std::env::temp_dir().join(format!("cc-panes-noroute-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    let credentials = Arc::new(SshCredentialService::new_memory());
    let service = SshConnectionService::new(credentials, dir.join("ssh-known-hosts"));
    assert!(
        service.machines_path.is_some(),
        "machines path must be derived from the known-hosts parent"
    );
    let mut password = info(Some(AuthMethod::Password));
    password.machine_id = Some("m1".to_string());
    assert!(!service.can_use_embedded_terminal(&password));
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn route_lookup_reads_proxy_and_jump_from_disk() {
    let json = format!(
        r#"{{"machines":[{},{{"id":"r1","name":"r1","host":"target.example","port":2222,"authMethod":"key","identityFile":"~/.ssh/id_ed25519","proxy":{{"kind":"http","host":"proxy.example","port":8080,"username":"proxyuser"}},"jumpHost":{{"machineId":"{}","port":22}},"createdAt":"2024-01-01T00:00:00Z","updatedAt":"2024-01-01T00:00:00Z"}}]}}"#,
        machine_json("jump1", "jump.example"),
        "jump1"
    );
    let (service, dir) = service_with_machines("lookup", &json);
    let machine = service
        .lookup_machine(Some("r1"))
        .expect("lookup ok")
        .expect("machine found");
    let route = MachineRoute::from_machine(&machine);
    let proxy = route.proxy.expect("proxy configured");
    assert_eq!(proxy.kind, SshProxyKind::Http);
    assert!(proxy.requires_credentials());
    assert_eq!(
        route.proxy_credential_id.as_deref(),
        Some("r1"),
        "proxy password must be keyed by the owning machine id"
    );
    let jump = route.jump.expect("jump configured");
    assert!(jump.uses_machine_reference());
    // 引用的跳板机本身可被解析，且它没有再嵌套跳板。
    let jump_machine = service
        .lookup_machine(jump.machine_id.as_deref())
        .expect("lookup ok")
        .expect("jump machine found");
    assert_eq!(jump_machine.host, "jump.example");
    assert!(jump_machine.jump_host.is_none());
    fs::remove_dir_all(&dir).ok();
}
