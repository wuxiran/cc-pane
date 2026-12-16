use super::*;
use crate::services::SshCredentialService;

fn service() -> (DeviceService, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let credentials = Arc::new(SshCredentialService::new_memory());
    let machines = Arc::new(SshMachineService::new(
        dir.path().join("ssh-machines.json"),
        credentials.clone(),
    ));
    let connection = Arc::new(SshConnectionService::new(
        credentials,
        dir.path().join("ssh-known-hosts"),
    ));
    (
        DeviceService::new(
            dir.path().join(DEVICES_FILE),
            Arc::new(MemoryDeviceTokenStore::default()),
            machines,
            connection,
        ),
        dir,
    )
}

#[test]
fn direct_device_roundtrip_persists_and_keeps_token_out_of_file() {
    let (service, dir) = service();
    let device = service
        .add(DeviceAddRequest {
            name: " Studio ".into(),
            connection: DeviceConnection::Direct {
                base_url: "http://studio.tailnet:8080/".into(),
            },
            token: Some("ccp_dev_secret".into()),
        })
        .expect("add");
    assert_eq!(device.name, "Studio");
    let endpoint = service.endpoint(&device.id).expect("endpoint");
    assert_eq!(endpoint.base_url, "http://studio.tailnet:8080");
    assert_eq!(endpoint.token.as_deref(), Some("ccp_dev_secret"));

    let file = std::fs::read_to_string(dir.path().join(DEVICES_FILE)).expect("file");
    assert!(!file.contains("ccp_dev_secret"));
    assert!(service.list()[0].has_token);

    service.remove(&device.id).expect("remove");
    assert!(service.list().is_empty());
}

#[test]
fn rejects_bad_input() {
    let (service, _dir) = service();
    assert!(service
        .add(DeviceAddRequest {
            name: "x".into(),
            connection: DeviceConnection::Direct {
                base_url: "studio:8080".into()
            },
            token: None,
        })
        .is_err());
    assert!(service
        .add(DeviceAddRequest {
            name: "x".into(),
            connection: DeviceConnection::Ssh {
                machine_id: "missing".into(),
                remote_port: 18765
            },
            token: None,
        })
        .is_err());
}
