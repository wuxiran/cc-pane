use super::*;
use crate::services::acp_bridge_routes::ORIGIN_HEADER;
use crate::services::heavy_job_routes::{self, DisabledHeavyJobEnvironment};
use serde_json::{json, Value};
use std::time::Duration;

fn test_listener() -> (PrivateBridge, Credentials) {
    let creds = Credentials {
        private: lifecycle::generate_token().into(),
        session: "session".into(),
        bridge: "bridge".into(),
    };
    let auth = BridgeCredentials::new(creds.session.clone(), creds.bridge.clone());
    let route = Router::new().fallback(move |mut req: Request| {
        let authorized = auth.authorize(&mut req);
        async move {
            if !authorized {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            assert!(!req.headers().contains_key(BRIDGE_ROLE_HEADER));
            axum::Json(json!({"origin": req.headers().get(ORIGIN_HEADER)
                .and_then(|v| v.to_str().ok())}))
            .into_response()
        }
    });
    let heavy_jobs = heavy_job_routes::router(Arc::new(HeavyJobGateState::new(
        creds.session.clone(),
        Arc::new(DisabledHeavyJobEnvironment),
    )));
    let routes = BridgeSubRouters {
        acp: route.clone(),
        mesh: route.clone(),
        automations: route.clone(),
        provider_export: route,
        heavy_jobs,
    };
    (serve(creds.clone(), routes).unwrap(), creds)
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
}

#[tokio::test]
async fn private_bridge_requires_private_bearer_and_preserves_origin_trust() {
    let (listener, creds) = test_listener();
    let base = &listener.endpoint.url;
    let private = &listener.endpoint.token;
    assert!(base.starts_with("http://127.0.0.1:"));
    let client = client();
    let probe = |path: &str, secret: &str, role: &str| {
        client
            .get(format!("{base}{path}"))
            .bearer_auth(secret)
            .header(BRIDGE_ROLE_HEADER, role)
            .header(ORIGIN_HEADER, "device%3APhone")
    };
    for secret in ["session", "bridge", ""] {
        assert_eq!(
            probe("/acp/chats", secret, "proxy")
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
    }
    assert_eq!(
        probe("/acp/chats", private, "unknown")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    for path in [
        "/acp/chats",
        "/mesh/bots",
        "/automations/",
        "/provider-export/redeem",
    ] {
        let session = probe(path, private, "session").send().await.unwrap();
        assert_eq!(session.status(), 200);
        assert_eq!(
            session.json::<Value>().await.unwrap(),
            json!({"origin":null})
        );
        let proxy = probe(path, private, "proxy").send().await.unwrap();
        assert_eq!(proxy.status(), 200);
        assert_eq!(
            proxy.json::<Value>().await.unwrap(),
            json!({"origin":"device%3APhone"})
        );
        creds.session.replace(format!("rotated-session-{path}"));
        creds.bridge.replace(format!("rotated-bridge-{path}"));
    }
    for path in ["/mcp", "/mcp-full", "/api/health", "/api/daemon/status"] {
        assert_eq!(
            probe(path, private, "session")
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
    }
    assert_eq!(
        probe("/api/heavy-jobs/", private, "proxy")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let snapshot = probe("/api/heavy-jobs/", private, "session")
        .send()
        .await
        .unwrap();
    assert_eq!(snapshot.status(), 200);
    assert_eq!(snapshot.json::<Value>().await.unwrap()["enabled"], false);
}

#[tokio::test]
async fn private_bridge_reconnect_uses_a_new_secret_and_retires_the_old_listener() {
    let (first, _) = test_listener();
    let (second, _) = test_listener();
    assert_ne!(first.endpoint.token, second.endpoint.token);
    let addr = first
        .endpoint
        .url
        .strip_prefix("http://")
        .unwrap()
        .to_owned();
    assert_ne!(first.endpoint.url, second.endpoint.url);
    drop(first);
    tokio::time::timeout(Duration::from_secs(3), async {
        while tokio::net::TcpStream::connect(&addr).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("disconnected bridge must close its socket");
}
