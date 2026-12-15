use serde_json::{json, Value};

use super::*;
use crate::shared_mcp_owner::enable;
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use cc_panes_core::services::shared_mcp_owner::Reply;
use cc_panes_core::services::SharedMcpService;
use cc_panes_core::{
    services::shared_mcp_owner::{CAPABILITY, PATH},
    utils::AppPaths,
};
use tower::ServiceExt;

#[tokio::test]
async fn private_service_requires_an_owner_and_does_not_echo_config() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::with_config_dir(
        dir.path().join("config"),
        Some(dir.path().to_string_lossy().into_owned()),
    );
    let cfg = crate::server::tests::test_config(
        "private",
        "127.0.0.1:0",
        Arc::new(crate::server::tests::MockTerminalBackend::default()),
    );
    let send = |token: &str, body: Value| {
        crate::server::router(cfg.clone()).oneshot(
            Request::post(PATH)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
    };
    let status = json!({"op":"status"});
    assert_eq!(
        send("private", status.clone()).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let owner = Arc::new(SharedMcpService::new(&paths));
    enable(&cfg, owner.clone()).unwrap();
    assert_eq!(
        send("session", status.clone()).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let config = json!({"op":"upsert","name":"fixture","config":{"command":"dummy","port":53000,"shared":false,"env":{"FIXTURE":"do-not-echo"}}});
    assert_eq!(
        send("private", config).await.unwrap().status(),
        StatusCode::OK
    );
    let response = send("private", status).await.unwrap();
    let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
    let reply: Reply = serde_json::from_slice(&bytes).unwrap();
    assert!(reply.servers.contains_key("fixture"));
    assert!(!String::from_utf8_lossy(&bytes).contains("do-not-echo"));
    let caps = crate::server::router(cfg.clone())
        .oneshot(
            Request::get("/api/daemon/status")
                .header("authorization", "Bearer private")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status: Value =
        serde_json::from_slice(&to_bytes(caps.into_body(), 65536).await.unwrap()).unwrap();
    assert!(status["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == CAPABILITY));
    owner.stop_health_check();
    owner.stop_all();
}

#[test]
fn failed_manifest_publication_stops_shared_mcp_and_releases_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::with_config_dir(
        dir.path().join("config"),
        Some(dir.path().to_string_lossy().into_owned()),
    );
    let blocked = dir.path().join("not-a-directory");
    std::fs::write(&blocked, b"fixture").unwrap();
    let cfg = crate::server::tests::test_config(
        "private",
        "127.0.0.1:0",
        Arc::new(crate::server::tests::MockTerminalBackend::default()),
    );
    let service = Arc::new(SharedMcpService::new(&paths));
    #[cfg(unix)]
    {
        let fixture = serde_json::from_value(json!({
            "command": "/bin/sleep",
            "args": ["60"],
            "shared": true,
            "port": 53521,
            "bridgeMode": "native-http"
        }))
        .unwrap();
        service.upsert_server("fixture", fixture).unwrap();
    }

    let publish = || -> anyhow::Result<()> {
        let _owner = crate::SharedMcpOwnerGuard::enable(&cfg, service.clone()).unwrap();
        #[cfg(unix)]
        assert!(service.get_all_status()[0].pid.is_some());
        crate::server::write_manifest(&blocked, &cfg)?;
        Ok(())
    };
    let error = publish().unwrap_err();
    assert!(error.is::<std::io::Error>());
    // Even while the config still references the service, its children are gone.
    #[cfg(unix)]
    assert!(service.get_all_status()[0].pid.is_none());
    drop(cfg);
    drop(service);

    // The health thread releases its Arc asynchronously after being unparked.
    let next = SharedMcpService::new(&paths);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while let Err(error) = next.claim_processes() {
        assert!(std::time::Instant::now() < deadline, "{error}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn handover_retries_do_not_block_the_daemon_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::with_config_dir(
        dir.path().join("config"),
        Some(dir.path().to_string_lossy().into_owned()),
    );
    let cfg = crate::server::tests::test_config(
        "private",
        "127.0.0.1:0",
        Arc::new(crate::server::tests::MockTerminalBackend::default()),
    );
    let old = SharedMcpService::new(&paths);
    old.claim_processes().unwrap();
    // The previous owner releases on this (only) runtime thread mid-handover.
    let release = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        drop(old);
    });
    let service = Arc::new(SharedMcpService::new(&paths));
    let owner = crate::SharedMcpOwnerGuard::enable_blocking(&cfg, service.clone())
        .await
        .expect("handover completes while the runtime keeps running");
    release.await.unwrap();
    assert!(service.owns_processes());
    drop(owner);
}
