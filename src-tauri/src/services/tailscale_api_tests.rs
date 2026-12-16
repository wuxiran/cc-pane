use super::*;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use std::sync::{Arc, Mutex};

const TOKEN: &str = "tskey-api-kTEST-secret";

fn authed(headers: &HeaderMap) -> bool {
    headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        == Some("Bearer tskey-api-kTEST-secret")
}

/// 最小的假 Tailscale API：记录写请求，校验 Bearer 令牌。
async fn fake_api(https: bool) -> (String, Arc<Mutex<Vec<String>>>) {
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = calls.clone();
    let log_keys = calls.clone();
    let log_auth = calls.clone();
    let app = Router::new()
        .route(
            "/tailnet/-/devices",
            get(|headers: HeaderMap| async move {
                if !authed(&headers) {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(serde_json::json!({"message": "bad token"})),
                    );
                }
                (
                    StatusCode::OK,
                    Json(serde_json::json!({ "devices": [
                    { "id": "111", "name": "mac.tail1.ts.net", "hostname": "mac", "os": "macOS",
                      "addresses": ["100.64.0.1"], "user": "me@example.com", "authorized": true,
                      "lastSeen": "2026-11-30T01:00:00Z", "nodeKey": "nodekey:abc" },
                    { "id": "222", "hostname": "phone", "os": "iOS", "authorized": false }
                ] })),
                )
            }),
        )
        .route(
            "/tailnet/-/settings",
            get(move || async move { Json(serde_json::json!({ "httpsEnabled": https })) }).patch(
                move |Json(body): Json<serde_json::Value>| async move {
                    log.lock().unwrap().push(format!("settings {body}"));
                    Json(serde_json::json!({ "httpsEnabled": true }))
                },
            ),
        )
        .route(
            "/tailnet/-/keys",
            post(move |Json(body): Json<serde_json::Value>| async move {
                log_keys.lock().unwrap().push(format!("keys {body}"));
                Json(serde_json::json!({ "id": "k1", "key": "tskey-auth-kONE-time" }))
            }),
        )
        .route(
            "/device/{id}/authorized",
            post(move |Path(id): Path<String>| async move {
                log_auth.lock().unwrap().push(format!("authorize {id}"));
                StatusCode::OK
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    (format!("http://{address}"), calls)
}

#[tokio::test]
async fn lists_devices_and_https_state() {
    let (base, _) = fake_api(false).await;
    let api = TailscaleApi::with_base(&base, TOKEN.to_string()).expect("client");
    let overview = api.overview().await.expect("overview");
    assert_eq!(overview.https_enabled, Some(false));
    assert_eq!(overview.devices.len(), 2);
    assert_eq!(overview.devices[0].name, "mac.tail1.ts.net");
    assert_eq!(overview.devices[0].addresses, vec!["100.64.0.1"]);
    assert!(overview.devices[0].authorized);
    // 缺字段的设备按默认值解析，待批准的能认出来
    assert_eq!(overview.devices[1].hostname, "phone");
    assert!(!overview.devices[1].authorized);
    assert_eq!(overview.devices[1].last_seen, None);
}

#[tokio::test]
async fn rejected_token_is_reported_as_unauthorized() {
    let (base, _) = fake_api(false).await;
    let api = TailscaleApi::with_base(&base, "tskey-api-wrong".to_string()).expect("client");
    assert_eq!(
        api.devices().await,
        Err(TailscaleServeError::ApiUnauthorized { status: 401 })
    );
}

#[tokio::test]
async fn writes_send_exactly_what_was_asked() {
    let (base, calls) = fake_api(false).await;
    let api = TailscaleApi::with_base(&base, TOKEN.to_string()).expect("client");
    api.enable_https().await.expect("https");
    api.authorize_device("222").await.expect("authorize");
    assert_eq!(
        api.create_login_key().await.as_deref(),
        Ok("tskey-auth-kONE-time")
    );
    let calls = calls.lock().unwrap().clone();
    assert_eq!(calls[0], r#"settings {"httpsEnabled":true}"#);
    assert_eq!(calls[1], "authorize 222");
    // 登录 key：一次性、短时、免审批
    let keys: serde_json::Value =
        serde_json::from_str(calls[2].strip_prefix("keys ").expect("keys")).expect("json");
    assert_eq!(keys["expirySeconds"], 300);
    assert_eq!(keys["capabilities"]["devices"]["create"]["reusable"], false);
    assert_eq!(
        keys["capabilities"]["devices"]["create"]["preauthorized"],
        true
    );
}

#[tokio::test]
async fn device_ids_cannot_escape_the_path() {
    let (base, calls) = fake_api(false).await;
    let api = TailscaleApi::with_base(&base, TOKEN.to_string()).expect("client");
    for bad in ["", "../tailnet/-/keys", "1/2", "a b", "x?y=1"] {
        assert!(api.authorize_device(bad).await.is_err(), "{bad:?}");
    }
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn api_errors_surface_the_server_message() {
    assert_eq!(
        api_failure(403, "{}"),
        TailscaleServeError::ApiUnauthorized { status: 403 }
    );
    assert_eq!(
        api_failure(400, r#"{"message":"tags required"}"#),
        TailscaleServeError::Failed {
            detail: "Tailscale API 400: tags required".to_string()
        }
    );
}
