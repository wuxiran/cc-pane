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

#[derive(Default)]
struct RecordingHook {
    events: Mutex<Vec<String>>,
}

impl RemoteSessionReleaseHook for RecordingHook {
    fn launch_released(&self, launch_id: &str) {
        self.events
            .lock()
            .unwrap()
            .push(format!("launch:{launch_id}"));
    }
    fn device_forgotten(&self, device_id: &str) {
        self.events
            .lock()
            .unwrap()
            .push(format!("device:{device_id}"));
    }
}

/// 只认一个本地 launchId 的本地后端（反查用）。
struct LocalLaunches;

impl TerminalBackend for LocalLaunches {
    fn create_session(&self, _request: CreateSessionRequest) -> AppResult<String> {
        Ok("unused".to_string())
    }
    fn write(&self, _session_id: &str, _data: &str) -> AppResult<()> {
        Ok(())
    }
    fn submit_text_to_session(&self, _session_id: &str, _text: &str) -> AppResult<()> {
        Ok(())
    }
    fn resize(&self, _session_id: &str, _cols: u16, _rows: u16) -> AppResult<()> {
        Ok(())
    }
    fn kill(&self, _session_id: &str) -> AppResult<()> {
        Ok(())
    }
    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
        Ok(Vec::new())
    }
    fn get_session_status(&self, _session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
        Ok(None)
    }
    fn get_session_output(&self, session_id: &str, _lines: usize) -> AppResult<SessionOutput> {
        Ok(SessionOutput {
            session_id: session_id.to_string(),
            lines: Vec::new(),
            exited: None,
            retained: None,
        })
    }
    fn get_session_replay_snapshot(
        &self,
        _session_id: &str,
    ) -> AppResult<Option<TerminalReplaySnapshot>> {
        Ok(None)
    }
    fn find_session_id_by_launch_id(&self, launch_id: &str) -> AppResult<Option<String>> {
        Ok((launch_id == "local-launch").then(|| "local-session".to_string()))
    }
}

fn direct_device(devices: &Arc<DeviceService>, name: &str) -> String {
    devices
        .add(DeviceAddRequest {
            name: name.into(),
            connection: DeviceConnection::Direct {
                base_url: "http://100.64.0.2:18765".into(),
            },
            token: Some("ccp_dev_x".into()),
        })
        .expect("device")
        .id
}

#[test]
fn launch_map_persists_separately_and_resolves_through_routing_backend() {
    let dir = tempfile::tempdir().expect("tempdir");
    let devices = devices(dir.path());
    let device = direct_device(&devices, "box");
    let path = dir.path().join(REMOTE_SESSIONS_FILE);
    let router = RemoteSessionRouter::new(path.clone(), directory(&devices));
    router.register("remote-session", &device);
    router.register_launch("remote-launch", "remote-session");

    // 旧文件格式不变：仍是 会话 id → 设备 id
    let sessions: HashMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(sessions.len(), 1);
    assert!(dir.path().join(REMOTE_SESSION_LAUNCHES_FILE).exists());

    // 重启后仍能反查；本地优先
    let router = Arc::new(RemoteSessionRouter::new(path, directory(&devices)));
    let routing = RoutingTerminalBackend::new(Arc::new(LocalLaunches), router.clone());
    assert_eq!(
        routing
            .find_session_id_by_launch_id("remote-launch")
            .unwrap()
            .as_deref(),
        Some("remote-session")
    );
    assert_eq!(
        routing
            .find_session_id_by_launch_id("local-launch")
            .unwrap()
            .as_deref(),
        Some("local-session")
    );
    assert_eq!(routing.find_session_id_by_launch_id("nope").unwrap(), None);

    // 会话解除登记后 launchId 不再命中
    router.unregister("remote-session");
    assert_eq!(router.session_for_launch("remote-launch"), None);
}

#[test]
fn unregister_and_forget_device_notify_release_hook() {
    let dir = tempfile::tempdir().expect("tempdir");
    let devices = devices(dir.path());
    let device = direct_device(&devices, "box");
    let router =
        RemoteSessionRouter::new(dir.path().join(REMOTE_SESSIONS_FILE), directory(&devices));
    let hook = Arc::new(RecordingHook::default());
    router.set_release_hook(hook.clone());

    router.register("s1", &device);
    router.register_launch("l1", "s1");
    router.register("s2", &device);
    router.register_launch("l2", "s2");
    router.register("s3", &device); // 没有 launchId（如 attach 来的）

    router.unregister("s3");
    router.unregister("s1");
    assert_eq!(*hook.events.lock().unwrap(), ["launch:l1"]);

    router.forget_device(&device);
    assert_eq!(
        *hook.events.lock().unwrap(),
        ["launch:l1".to_string(), format!("device:{device}")]
    );
    assert_eq!(router.session_for_launch("l2"), None);
    let launches: HashMap<String, String> = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join(REMOTE_SESSION_LAUNCHES_FILE)).unwrap(),
    )
    .unwrap();
    assert!(launches.is_empty());
}
