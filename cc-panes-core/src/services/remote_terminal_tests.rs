use super::*;
use crate::models::{DeviceAddRequest, DeviceConnection};
use crate::services::{
    MemoryDeviceTokenStore, SshConnectionService, SshCredentialService, SshMachineService,
};

fn devices(dir: &std::path::Path) -> Arc<DeviceService> {
    let credentials = Arc::new(SshCredentialService::new_memory());
    Arc::new(DeviceService::new(
        dir.join("devices.json"),
        Arc::new(MemoryDeviceTokenStore::default()),
        Arc::new(SshMachineService::new(
            dir.join("ssh-machines.json"),
            credentials.clone(),
        )),
        Arc::new(SshConnectionService::new(
            credentials,
            dir.join("ssh-known-hosts"),
        )),
    ))
}

fn directory(devices: &Arc<DeviceService>) -> Arc<DeviceDirectory> {
    Arc::new(DeviceDirectory::follower(devices.clone()))
}

#[test]
fn lost_write_response_resets_client_without_replaying_the_command() {
    let tmp = tempfile::tempdir().unwrap();
    let saved = devices(tmp.path());
    let device = saved
        .add(DeviceAddRequest {
            name: "offline test".into(),
            connection: DeviceConnection::Direct {
                base_url: "http://127.0.0.1:1".into(),
            },
            token: Some("ccp_dev_fixture".into()),
        })
        .unwrap();
    let remote = DeviceTerminalBackend::new(device.id, directory(&saved));
    let first = remote.inner().unwrap();
    let mut sent = 0;
    let response: AppResult<()> = remote.mutate(|_| {
        sent += 1;
        Err(AppError::coded(
            "DAEMON_REQUEST_OUTCOME_UNKNOWN",
            "connection reset",
        ))
    });
    assert_eq!(
        response.unwrap_err().code(),
        Some("DAEMON_REQUEST_OUTCOME_UNKNOWN")
    );
    assert_eq!(sent, 1);
    assert!(!Arc::ptr_eq(&first, &remote.inner().unwrap()));
    let attempts = std::cell::Cell::new(0);
    remote
        .read(|_| {
            attempts.set(attempts.get() + 1);
            if attempts.get() == 1 {
                Err(AppError::from("connection reset"))
            } else {
                Ok(())
            }
        })
        .unwrap();
    assert_eq!(attempts.get(), 2);
}

#[tokio::test]
async fn paired_attach_requires_ordinary_web_adoption_and_retries_after_conflict() {
    use axum::http::{HeaderMap, Method, StatusCode, Uri};
    use axum::{Json, Router};
    use serde_json::json;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    let app = Router::new().fallback(
        move |method: Method, uri: Uri, headers: HeaderMap, body: String| {
            let seen = seen.clone();
            async move {
                // 地址择优的免鉴权存活探测，不属于会话请求。
                if uri.path() == "/api/health" {
                    assert!(headers.get("authorization").is_none());
                    return (StatusCode::OK, Json(json!({"ok": true})));
                }
                let mut requests = seen.lock().unwrap();
                requests.push(format!("{method} {}", uri.path()));
                let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
                if auth != Some("Bearer ccp_dev_fixture") {
                    return (StatusCode::UNAUTHORIZED, Json(json!(null)));
                }
                let value = match uri.path() {
                    "/api/sessions/old/status" => json!({
                        "sessionId": "old", "status": "idle", "lastOutputAt": 1, "updatedAt": 1
                    }),
                    "/api/sessions/old/adopt" if body == "{}" => json!(requests.len() == 4),
                    "/api/sessions" => json!({"sessionId":"new"}),
                    _ => return (StatusCode::NOT_FOUND, Json(json!(null))),
                };
                (StatusCode::OK, Json(value))
            }
        },
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        let dir = tempfile::tempdir().unwrap();
        let devices = devices(dir.path());
        let device = devices
            .add(DeviceAddRequest {
                name: "paired".into(),
                connection: DeviceConnection::Direct {
                    base_url: format!("http://{addr}"),
                },
                token: Some("ccp_dev_fixture".into()),
            })
            .unwrap();
        let router =
            RemoteSessionRouter::new(dir.path().join(REMOTE_SESSIONS_FILE), directory(&devices));
        let conflict = router.attach_session("old", &device.id).unwrap_err();
        assert_eq!(conflict.code(), Some("SESSION_CLAIMED"));
        assert!(router.is_empty());
        router.attach_session("old", &device.id).unwrap();
        let remote = router.backend_for_session("old").unwrap();
        let ws = remote.event_stream_url("old").unwrap();
        assert!(ws.starts_with(&format!(
            "ws://{addr}/ws/old?token=ccp_dev_fixture&instanceId="
        )));
        assert_eq!(
            remote.force_adopt_session("old").unwrap_err().code(),
            Some("FORCE_ADOPT_REMOTE_DENIED")
        );
        remote.release_session("old").unwrap();
        let request = serde_json::from_value(json!({
            "projectPath":"D:/fixture","workspaceName":"test","cols":120,"rows":32,"cliTool":"none"
        }))
        .unwrap();
        assert_eq!(remote.create_session(request).unwrap(), "new");
        // A missing Web route cannot be interpreted as a successful legacy daemon claim.
        assert!(remote.adopt_session("missing").is_err());
    })
    .await
    .unwrap();
    server.abort();
    assert_eq!(
        *requests.lock().unwrap(),
        [
            "GET /api/sessions/old/status",
            "POST /api/sessions/old/adopt",
            "GET /api/sessions/old/status",
            "POST /api/sessions/old/adopt",
            "POST /api/sessions",
            "POST /api/sessions/missing/adopt",
        ]
    );
}

#[test]
fn registry_persists_and_drops_sessions_of_removed_devices() {
    let dir = tempfile::tempdir().expect("tempdir");
    let devices = devices(dir.path());
    let device = devices
        .add(DeviceAddRequest {
            name: "box".into(),
            connection: DeviceConnection::Direct {
                base_url: "http://100.64.0.2:18765".into(),
            },
            token: Some("ccp_dev_x".into()),
        })
        .expect("device");
    let path = dir.path().join(REMOTE_SESSIONS_FILE);

    let router = RemoteSessionRouter::new(path.clone(), directory(&devices));
    assert!(router.is_empty());
    router.register("s1", &device.id);
    assert!(router.backend_for_session("s1").is_some());
    assert!(router.backend_for_session("local").is_none());

    // 重启后登记仍在
    let reloaded = RemoteSessionRouter::new(path.clone(), directory(&devices));
    assert_eq!(
        reloaded.device_of("s1").as_deref(),
        Some(device.id.as_str())
    );

    // 设备被删后不再路由（交回本地后端），forget_device 清理登记
    devices.remove(&device.id).expect("remove");
    assert!(reloaded.backend_for_session("s1").is_none());
    reloaded.forget_device(&device.id);
    assert!(reloaded.is_empty());
    assert!(RemoteSessionRouter::new(path, directory(&devices)).is_empty());
}
