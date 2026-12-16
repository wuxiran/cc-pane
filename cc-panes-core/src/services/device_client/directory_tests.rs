use super::super::address::{classify_proof, ProofOutcome};
use super::super::http::{get as peer_get, DeviceHttpError};
use super::*;

fn spawn_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> std::thread::JoinHandle<T> {
    std::thread::Builder::new().spawn(work).unwrap()
}

#[test]
fn a_held_follower_connection_never_delays_ssh_resolution_or_its_retry() {
    use crate::services::{
        MemoryDeviceTokenStore, SshConnectionService, SshCredentialService, SshMachineService,
    };
    use std::sync::mpsc;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    drop(crate::repository::Database::new(path.clone()).unwrap());
    let follower = Arc::new(
        crate::repository::Database::open_follower(
            &path,
            crate::repository::daemon_follower_window(),
        )
        .unwrap()
        .database,
    );
    let credentials = Arc::new(SshCredentialService::new_memory());
    let devices = Arc::new(DeviceService::new(
        dir.path().join("devices.json"),
        Arc::new(MemoryDeviceTokenStore::default()),
        Arc::new(SshMachineService::new(
            dir.path().join("ssh-machines.json"),
            credentials.clone(),
        )),
        Arc::new(SshConnectionService::new(
            credentials,
            dir.path().join("ssh-known-hosts"),
        )),
    ));
    let (locked_tx, locked) = mpsc::channel();
    let (release, release_rx) = mpsc::channel::<()>();
    let holder = {
        let db = follower.clone();
        spawn_thread(move || {
            db.follower_read(|_| {
                locked_tx.send(()).unwrap();
                let _ = release_rx.recv();
                Ok(())
            })
        })
    };
    locked.recv().unwrap();
    // An SSH device whose forward is already up (the resolver is the
    // fake part); the record read goes to the held follower connection.
    let source = RecordSource::Follower(Arc::downgrade(&follower));
    let device = Device {
        id: "ssh-1".into(),
        name: "Box".into(),
        connection: DeviceConnection::Ssh {
            machine_id: "machine".into(),
            remote_port: 4100,
        },
        created_at: String::new(),
    };
    // First the forward is down, then it recovers; the follower stays held.
    let (done_tx, done) = mpsc::channel();
    {
        let devices = devices.clone();
        spawn_thread(move || {
            for up in [false, true] {
                let looked_up = run_lookup(
                    "ssh-1",
                    Some(device.clone()),
                    || match up {
                        true => Ok(DeviceEndpoint {
                            device_id: "ssh-1".into(),
                            name: "Box".into(),
                            base_url: "http://127.0.0.1:4100".into(),
                            token: Some("token".into()),
                        }),
                        false => Err(anyhow::anyhow!("forward is down")),
                    },
                    || source.record(&devices, "ssh-1"),
                );
                let _ = done_tx.send(looked_up);
            }
        });
    }
    let failed = done.recv_timeout(Duration::from_secs(2));
    let retried = done.recv_timeout(Duration::from_secs(2));
    release.send(()).unwrap();
    holder.join().unwrap().unwrap();
    let failed = failed.expect("a failed SSH lookup waited on the follower connection");
    assert!(failed.resolved.is_err() && failed.record.is_none());
    let retried = retried.expect("the retry waited on the follower connection");
    assert_eq!(retried.resolved.unwrap().base_url, "http://127.0.0.1:4100");
    assert!(retried.record.is_none());
}

#[test]
fn detach_does_not_wait_for_a_blocked_follower_read() {
    use crate::services::{
        MemoryDeviceTokenStore, SshConnectionService, SshCredentialService, SshMachineService,
    };
    use std::sync::mpsc;
    use std::thread;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let _desktop = crate::repository::Database::new(path.clone()).unwrap();
    let follower = Arc::new(
        crate::repository::Database::open_follower(
            &path,
            crate::repository::daemon_follower_window(),
        )
        .unwrap()
        .database,
    );
    let credentials = Arc::new(SshCredentialService::new_memory());
    let devices = Arc::new(DeviceService::new(
        dir.path().join("devices.json"),
        Arc::new(MemoryDeviceTokenStore::default()),
        Arc::new(SshMachineService::new(
            dir.path().join("ssh-machines.json"),
            credentials.clone(),
        )),
        Arc::new(SshConnectionService::new(
            credentials,
            dir.path().join("ssh-known-hosts"),
        )),
    ));
    let peers = Arc::new(DeviceDirectory::follower(devices));
    peers.attach(&follower);

    // Hold the follower connection so the next peer lookup blocks on it.
    let (locked_tx, locked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let holder = {
        let db = follower.clone();
        spawn_thread(move || {
            db.follower_read(|_| {
                locked_tx.send(()).unwrap();
                let _ = release_rx.recv();
                Ok(())
            })
        })
    };
    locked_rx.recv().unwrap();
    let reader = {
        let peers = peers.clone();
        spawn_thread(move || peers.record("dev-1"))
    };
    thread::sleep(Duration::from_millis(200));

    let (done_tx, done_rx) = mpsc::channel();
    {
        let peers = peers.clone();
        spawn_thread(move || {
            peers.detach();
            let _ = done_tx.send(());
        });
    }
    let detached = done_rx.recv_timeout(Duration::from_secs(2)).is_ok();
    release_tx.send(()).unwrap();
    holder.join().unwrap().unwrap();
    assert_eq!(reader.join().unwrap().device_id, "dev-1");
    assert!(detached, "detach waited for a blocked follower read");
}

#[test]
fn unsupported_peer_statuses() {
    assert!(DeviceHttpError::Status(404, None, String::new()).unsupported());
    assert!(
        DeviceHttpError::Status(503, Some("ACP_HOST_UNAVAILABLE".into()), String::new())
            .unsupported()
    );
    assert!(
        !DeviceHttpError::Status(403, Some("BOT_REMOTE_DENIED".into()), String::new())
            .unsupported()
    );
    assert!(!DeviceHttpError::Unauthorized.unsupported());
}

#[derive(Clone, Copy, PartialEq)]
enum Challenge {
    /// 正确回答（真对端）。
    Honest,
    /// 冒充者：不知道令牌，乱回。
    Forged,
    /// 旧版本：没有 challenge 接口。
    Missing,
}

/// 起一台假对端：`/api/health` 恒通、`/api/bots` 要求设备令牌、challenge 按模式回答。
/// 返回地址与「收到过的 Bearer」记录（冒充者能不能拿到令牌就看它）。
async fn spawn_peer(challenge: Challenge) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    use axum::{
        http::HeaderMap,
        routing::{get, post},
        Json, Router,
    };
    let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let bots_seen = seen.clone();
    let mut app = Router::new()
        .route(
            "/api/health",
            get(|| async { Json(serde_json::json!({"ok": true})) }),
        )
        .route(
            "/api/bots",
            get(move |headers: HeaderMap| {
                let seen = bots_seen.clone();
                async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    seen.lock().unwrap().push(auth.clone());
                    if auth == "Bearer ccp_dev_peer" {
                        Ok(Json(serde_json::json!([{"id": "r1", "name": "Remote"}])))
                    } else {
                        Err(axum::http::StatusCode::UNAUTHORIZED)
                    }
                }
            }),
        );
    if challenge != Challenge::Missing {
        app = app.route(
            "/api/device/challenge",
            post(move |Json(body): Json<Value>| async move {
                let nonce = body["nonce"].as_str().unwrap_or_default().to_string();
                let proof = if challenge == Challenge::Honest {
                    crate::services::mesh_proof::expected_proof("ccp_dev_peer", &nonce).1
                } else {
                    "00".repeat(32)
                };
                Json(serde_json::json!({"proof": proof}))
            }),
        );
    }
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, seen)
}

fn directory_with_device(dir: &tempfile::TempDir, manual_url: &str) -> (DeviceDirectory, String) {
    use crate::models::{DeviceAddRequest, DeviceConnection};
    use crate::services::{
        MemoryDeviceTokenStore, SshConnectionService, SshCredentialService, SshMachineService,
    };
    let credentials = Arc::new(SshCredentialService::new_memory());
    let devices = Arc::new(DeviceService::new(
        dir.path().join("devices.json"),
        Arc::new(MemoryDeviceTokenStore::default()),
        Arc::new(SshMachineService::new(
            dir.path().join("ssh-machines.json"),
            credentials.clone(),
        )),
        Arc::new(SshConnectionService::new(
            credentials,
            dir.path().join("known-hosts"),
        )),
    ));
    let device = devices
        .add(DeviceAddRequest {
            name: "Studio".into(),
            connection: DeviceConnection::Direct {
                base_url: manual_url.into(),
            },
            token: Some("ccp_dev_peer".into()),
        })
        .unwrap();
    let db = Arc::new(crate::repository::Database::new(dir.path().join("data.db")).unwrap());
    let directory = DeviceDirectory::new(devices, Arc::new(MeshPeerRepository::new(db)));
    let mut record = directory.record(&device.id);
    record.instance_id = Some("inst-b".into());
    directory.save(&record);
    (directory, device.id)
}

/// 真对端只有 Tailscale 地址能通：发现结果只是候选，用户确认后要过持有证明，
/// 通过才带令牌拿 `/api/bots`。
#[tokio::test]
async fn confirmed_discovered_address_is_used_after_possession_proof() {
    let (live, _) = spawn_peer(Challenge::Honest).await;
    let dir = tempfile::tempdir().unwrap();
    // 手填地址是个关着的端口；真正能通的地址来自「发现」。
    let (directory, device_id) = directory_with_device(&dir, "http://127.0.0.1:9");
    assert_eq!(
        directory.attach_address(Some("inst-b"), &live),
        AttachOutcome::Candidate(device_id.clone()),
        "instance id match is only a candidate"
    );
    assert!(
        directory.endpoint(&device_id).await.is_err(),
        "unconfirmed candidates are never dialled"
    );
    directory
        .confirm_address(&device_id, &live, MeshAddressSource::Tailscale)
        .unwrap();
    assert_eq!(
        directory.attach_address(Some("other"), &live),
        AttachOutcome::Known(device_id.clone())
    );

    let endpoint = directory.endpoint(&device_id).await.unwrap();
    assert_eq!(endpoint.base_url, live);
    let saved = directory.record(&device_id);
    assert_eq!(saved.preferred_url.as_deref(), Some(live.as_str()));
    assert!(saved.last_seen_at.is_some());
    let bots = peer_get(&endpoint, "/api/bots").await.unwrap();
    assert_eq!(
        crate::services::bot_mesh::parse_bot_list(&bots)[0].name,
        "Remote"
    );
    let anonymous = DeviceEndpoint {
        token: None,
        ..endpoint
    };
    assert!(matches!(
        peer_get(&anonymous, "/api/bots").await,
        Err(DeviceHttpError::Unauthorized)
    ));
}

/// 冒充者（伪造 mDNS 同实例 id）即使被用户确认，也答不出证明，拿不到令牌；
/// 旧版本对端（无 challenge）的自动发现地址同样不发令牌。
#[tokio::test]
async fn forged_or_legacy_discovered_peers_never_receive_the_token() {
    for mode in [Challenge::Forged, Challenge::Missing] {
        let (fake, seen) = spawn_peer(mode).await;
        let dir = tempfile::tempdir().unwrap();
        let (directory, device_id) = directory_with_device(&dir, "http://127.0.0.1:9");
        directory
            .confirm_address(&device_id, &fake, MeshAddressSource::Lan)
            .unwrap();
        let error = directory.endpoint(&device_id).await.unwrap_err();
        assert_eq!(error.code(), Some("MESH_PEER_UNREACHABLE"));
        assert!(seen.lock().unwrap().is_empty(), "token must not leak");
    }
}

/// 旧版本对端：手填地址照常带令牌（用户亲手填的，不需要证明）。
#[tokio::test]
async fn manual_address_works_with_legacy_peers() {
    let (live, seen) = spawn_peer(Challenge::Missing).await;
    let dir = tempfile::tempdir().unwrap();
    let (directory, device_id) = directory_with_device(&dir, &live);
    let endpoint = directory.endpoint(&device_id).await.unwrap();
    assert_eq!(endpoint.base_url, live);
    peer_get(&endpoint, "/api/bots").await.unwrap();
    assert_eq!(seen.lock().unwrap().as_slice(), ["Bearer ccp_dev_peer"]);
}

/// 会数探测次数的假对端：`/api/health` 按开关应答，challenge 恒诚实。
async fn spawn_counting_peer(healthy: bool) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    use axum::{routing::get, routing::post, Json, Router};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let probes = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (health, challenge) = (probes.clone(), probes.clone());
    let app = Router::new()
        .route(
            "/api/health",
            get(move || async move {
                health.fetch_add(1, Ordering::SeqCst);
                Json(serde_json::json!({"ok": healthy}))
            }),
        )
        .route(
            "/api/device/challenge",
            post(move |Json(body): Json<Value>| async move {
                challenge.fetch_add(1, Ordering::SeqCst);
                let nonce = body["nonce"].as_str().unwrap_or_default().to_string();
                let proof = crate::services::mesh_proof::expected_proof("ccp_dev_peer", &nonce).1;
                Json(serde_json::json!({"proof": proof}))
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, probes)
}

fn expire_terminal_pick(directory: &DeviceDirectory, device_id: &str) {
    let slot = directory.terminal_picks.lock().unwrap()[device_id].clone();
    slot.lock().unwrap().as_mut().unwrap().expires_at = Some(Instant::now());
}

/// 换了 IP 的设备：手填地址不通，终端切到已确认的发现地址；缓存到期必须重过证明。
/// 在 tokio 工作线程里调用（事件桥就是这样用的），不能 panic。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_switches_to_a_confirmed_address_and_reproves_it_after_expiry() {
    use std::sync::atomic::Ordering;
    let (live, probes) = spawn_counting_peer(true).await;
    let dir = tempfile::tempdir().unwrap();
    let (directory, device_id) = directory_with_device(&dir, "http://127.0.0.1:9");
    directory
        .confirm_address(&device_id, &live, MeshAddressSource::Tailscale)
        .unwrap();
    tokio::spawn(async move {
        let endpoint = directory.terminal_endpoint(&device_id).unwrap();
        assert_eq!(endpoint.base_url, live);
        assert_eq!(endpoint.token.as_deref(), Some("ccp_dev_peer"));
        assert_eq!(
            directory.record(&device_id).preferred_url.as_deref(),
            Some(live.as_str())
        );
        let first = probes.load(Ordering::SeqCst);
        directory.terminal_endpoint(&device_id).unwrap();
        assert_eq!(probes.load(Ordering::SeqCst), first, "cached");
        expire_terminal_pick(&directory, &device_id);
        directory.terminal_endpoint(&device_id).unwrap();
        assert_eq!(probes.load(Ordering::SeqCst), first + 1, "proven again");
    })
    .await
    .unwrap();
}

/// 已在用的发现地址被别的机器占用：到期重验不过，就不再指向它。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_drops_a_discovered_address_that_fails_to_prove_itself_again() {
    let (live, _) = spawn_peer(Challenge::Honest).await;
    let dir = tempfile::tempdir().unwrap();
    let (directory, device_id) = directory_with_device(&dir, "http://127.0.0.1:9");
    directory
        .confirm_address(&device_id, &live, MeshAddressSource::Tailscale)
        .unwrap();
    assert_eq!(
        directory.terminal_endpoint(&device_id).unwrap().base_url,
        live
    );
    // 同一个缓存项换成冒充者的地址，等价于这个 IP 换了主人。
    let (fake, _) = spawn_peer(Challenge::Forged).await;
    let mut record = directory.record(&device_id);
    record.addresses.retain(|address| address.url != live);
    record.preferred_url = Some(fake.clone());
    record.merge_address(&fake, MeshAddressSource::Tailscale);
    directory.save(&record);
    let slot = directory.terminal_picks.lock().unwrap()[&device_id].clone();
    slot.lock().unwrap().as_mut().unwrap().url = fake.clone();
    expire_terminal_pick(&directory, &device_id);
    assert_eq!(
        directory.terminal_endpoint(&device_id).unwrap().base_url,
        "http://127.0.0.1:9"
    );
}

/// 健康检查没通过时，面板 / 审批仍用手填地址发真实请求；不会退到未证明的发现地址。
#[tokio::test]
async fn panel_falls_back_to_the_manual_address_only() {
    let (slow, _) = spawn_counting_peer(false).await;
    let (fake, _) = spawn_peer(Challenge::Forged).await;
    let dir = tempfile::tempdir().unwrap();
    let (directory, device_id) = directory_with_device(&dir, &slow);
    directory
        .confirm_address(&device_id, &fake, MeshAddressSource::Lan)
        .unwrap();
    assert!(directory.endpoint(&device_id).await.is_err());
    let endpoint = directory.endpoint_or_manual(&device_id).await.unwrap();
    assert_eq!(endpoint.base_url, slow);
    assert_eq!(endpoint.token.as_deref(), Some("ccp_dev_peer"));
    assert!(directory.endpoint_or_manual("missing").await.is_err());
}

/// 探测期间确认的新地址不能被探测结果盖掉；已删除的设备不能被写回来。
#[tokio::test]
async fn noting_a_pick_keeps_concurrent_edits() {
    let dir = tempfile::tempdir().unwrap();
    let (directory, device_id) = directory_with_device(&dir, "http://127.0.0.1:9");
    let added = "http://100.64.0.9:18765";
    directory
        .confirm_address(&device_id, added, MeshAddressSource::Tailscale)
        .unwrap();
    directory.note_pick(&device_id, Some("http://127.0.0.1:9"));
    let record = directory.record(&device_id);
    assert_eq!(record.preferred_url.as_deref(), Some("http://127.0.0.1:9"));
    assert!(record.source_of(added).is_some());

    directory.devices().remove(&device_id).unwrap();
    directory.forget(&device_id);
    directory.note_pick(&device_id, Some("http://127.0.0.1:9"));
    assert!(directory.record(&device_id).preferred_url.is_none());
}

/// 冒充者 / 旧版本的发现地址通不过证明：终端退回手填地址，绝不指向它们。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_never_targets_unproven_discovered_addresses() {
    for mode in [Challenge::Forged, Challenge::Missing] {
        let (fake, _) = spawn_peer(mode).await;
        let dir = tempfile::tempdir().unwrap();
        let (directory, device_id) = directory_with_device(&dir, "http://127.0.0.1:9");
        directory
            .confirm_address(&device_id, &fake, MeshAddressSource::Lan)
            .unwrap();
        let endpoint = directory.terminal_endpoint(&device_id).unwrap();
        assert_eq!(endpoint.base_url, "http://127.0.0.1:9");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_pick_is_cached_until_invalidated_or_the_token_changes() {
    use std::sync::atomic::Ordering;
    let (live, probes) = spawn_counting_peer(true).await;
    let dir = tempfile::tempdir().unwrap();
    let (directory, device_id) = directory_with_device(&dir, &live);
    for _ in 0..5 {
        let endpoint = directory.terminal_endpoint(&device_id).unwrap();
        assert_eq!(endpoint.base_url, live);
    }
    assert_eq!(probes.load(Ordering::SeqCst), 1);
    directory.invalidate(&device_id);
    directory.terminal_endpoint(&device_id).unwrap();
    assert_eq!(probes.load(Ordering::SeqCst), 2);
    directory
        .devices()
        .set_token(&device_id, "ccp_dev_new")
        .unwrap();
    let endpoint = directory.terminal_endpoint(&device_id).unwrap();
    assert_eq!(endpoint.token.as_deref(), Some("ccp_dev_new"));
    assert_eq!(probes.load(Ordering::SeqCst), 3);
}

/// 离线：退回手填地址；失败后的 `invalidate` 也不会触发每次按键一轮的探测。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_terminal_falls_back_to_the_manual_address_without_probing_every_call() {
    use std::sync::atomic::Ordering;
    let (down, probes) = spawn_counting_peer(false).await;
    let dir = tempfile::tempdir().unwrap();
    let (directory, device_id) = directory_with_device(&dir, &down);
    for _ in 0..5 {
        let endpoint = directory.terminal_endpoint(&device_id).unwrap();
        assert_eq!(endpoint.base_url, down);
        directory.invalidate(&device_id);
    }
    assert_eq!(probes.load(Ordering::SeqCst), 1);
    expire_terminal_pick(&directory, &device_id);
    directory.terminal_endpoint(&device_id).unwrap();
    assert_eq!(probes.load(Ordering::SeqCst), 2);
}

#[test]
fn proof_classification() {
    let eq = |a: &str, b: &str| a == b;
    let ok = serde_json::json!({"proof": "abc"});
    assert_eq!(
        classify_proof(200, Some(&ok), "abc", eq),
        ProofOutcome::Verified
    );
    assert_eq!(
        classify_proof(200, Some(&ok), "xyz", eq),
        ProofOutcome::Failed
    );
    let unknown = serde_json::json!({"code": "MESH_CHALLENGE_UNKNOWN"});
    assert_eq!(
        classify_proof(404, Some(&unknown), "abc", eq),
        ProofOutcome::Failed
    );
    assert_eq!(
        classify_proof(404, None, "abc", eq),
        ProofOutcome::Unsupported
    );
    assert_eq!(
        classify_proof(405, None, "abc", eq),
        ProofOutcome::Unsupported
    );
    assert_eq!(
        classify_proof(200, None, "abc", eq),
        ProofOutcome::Unsupported
    );
    assert_eq!(classify_proof(500, None, "abc", eq), ProofOutcome::Failed);
}

#[test]
fn last_seen_writes_are_throttled() {
    let now = chrono::Utc::now();
    assert!(last_seen_stale(None, now));
    assert!(last_seen_stale(Some("garbage"), now));
    let recent = (now - chrono::Duration::seconds(5)).to_rfc3339();
    assert!(!last_seen_stale(Some(&recent), now));
    let old = (now - chrono::Duration::seconds(120)).to_rfc3339();
    assert!(last_seen_stale(Some(&old), now));
}

#[test]
fn peer_errors_keep_remote_codes() {
    let error = DeviceHttpError::Status(409, Some("MESH_LOOP_DETECTED".into()), "x".into())
        .into_app_error();
    assert_eq!(error.code(), Some("MESH_LOOP_DETECTED"));
    assert_eq!(
        DeviceHttpError::Unauthorized.into_app_error().code(),
        Some("MESH_PEER_UNAUTHORIZED")
    );
}
