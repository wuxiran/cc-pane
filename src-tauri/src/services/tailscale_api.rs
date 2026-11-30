//! Tailscale 官方 API 客户端（凭证管理的「API 令牌」层级，用户主动开启后才会用到）。
//!
//! 只做四件事：列出 tailnet 设备、批准等待中的设备、开启 HTTPS（Serve 的前提）、
//! 换一把一次性 auth key 给本机登录。不删设备、不改 ACL。令牌值不进日志。

use super::tailscale_service::{truncate, TailscaleServeError};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::time::Duration;

const API_BASE: &str = "https://api.tailscale.com/api/v2";
const API_TIMEOUT: Duration = Duration::from_secs(15);
/// 换出来的登录 key 只给紧接着的那一次 `tailscale up` 用。
const LOGIN_KEY_TTL_SECS: u32 = 300;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TailnetDevice {
    pub id: String,
    /// MagicDNS 全名（`mac.tailnet.ts.net`）
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub addresses: Vec<String>,
    #[serde(default)]
    pub user: String,
    /// false = 还在等管理员批准（tailnet 开了设备审批时）
    #[serde(default)]
    pub authorized: bool,
    #[serde(default)]
    pub last_seen: Option<String>,
}

#[derive(Deserialize)]
struct DeviceList {
    #[serde(default)]
    devices: Vec<TailnetDevice>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TailnetOverview {
    pub devices: Vec<TailnetDevice>,
    /// tailnet 是否已开启 HTTPS 证书；None = 令牌读不到这项设置
    pub https_enabled: Option<bool>,
}

pub struct TailscaleApi {
    base: String,
    token: String,
    client: reqwest::Client,
}

impl TailscaleApi {
    pub fn new(token: String) -> Result<Self, TailscaleServeError> {
        Self::with_base(API_BASE, token)
    }

    pub fn with_base(base: &str, token: String) -> Result<Self, TailscaleServeError> {
        let client = reqwest::Client::builder()
            .timeout(API_TIMEOUT)
            .build()
            .map_err(request_failure)?;
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            token,
            client,
        })
    }

    /// `-` = 令牌所属的 tailnet。
    fn tailnet(&self, path: &str) -> String {
        format!("{}/tailnet/-/{path}", self.base)
    }

    async fn send<T: DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T, TailscaleServeError> {
        let response = request
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(request_failure)?;
        let status = response.status();
        let body = response.text().await.map_err(request_failure)?;
        if !status.is_success() {
            return Err(api_failure(status.as_u16(), &body));
        }
        serde_json::from_str(&body).map_err(|error| TailscaleServeError::Failed {
            detail: format!("unexpected Tailscale API response: {error}"),
        })
    }

    pub async fn devices(&self) -> Result<Vec<TailnetDevice>, TailscaleServeError> {
        let list: DeviceList = self.send(self.client.get(self.tailnet("devices"))).await?;
        Ok(list.devices)
    }

    pub async fn https_enabled(&self) -> Result<bool, TailscaleServeError> {
        let settings: serde_json::Value =
            self.send(self.client.get(self.tailnet("settings"))).await?;
        Ok(settings
            .get("httpsEnabled")
            .and_then(|value| value.as_bool())
            .unwrap_or(false))
    }

    /// 设备列表 + HTTPS 开关。读不到设置（令牌没有这项权限）不算失败，列表照给。
    pub async fn overview(&self) -> Result<TailnetOverview, TailscaleServeError> {
        let devices = self.devices().await?;
        Ok(TailnetOverview {
            devices,
            https_enabled: self.https_enabled().await.ok(),
        })
    }

    pub async fn enable_https(&self) -> Result<(), TailscaleServeError> {
        let request = self
            .client
            .patch(self.tailnet("settings"))
            .json(&serde_json::json!({ "httpsEnabled": true }));
        self.send::<serde_json::Value>(request).await.map(|_| ())
    }

    pub async fn authorize_device(&self, device_id: &str) -> Result<(), TailscaleServeError> {
        if !is_device_id(device_id) {
            return Err(TailscaleServeError::Failed {
                detail: "invalid device id".to_string(),
            });
        }
        let request = self
            .client
            .post(format!("{}/device/{device_id}/authorized", self.base))
            .json(&serde_json::json!({ "authorized": true }));
        // 成功时响应体为空或 `{}`，不解析
        let response = request
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(request_failure)?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let body = response.text().await.unwrap_or_default();
        Err(api_failure(status.as_u16(), &body))
    }

    /// 换一把一次性、5 分钟有效、免审批的 auth key，只用于紧接着登录本机。
    pub async fn create_login_key(&self) -> Result<String, TailscaleServeError> {
        let request = self
            .client
            .post(self.tailnet("keys"))
            .json(&login_key_body());
        let created: serde_json::Value = self.send(request).await?;
        created
            .get("key")
            .and_then(|key| key.as_str())
            .filter(|key| !key.is_empty())
            .map(str::to_string)
            .ok_or_else(|| TailscaleServeError::Failed {
                detail: "Tailscale API returned no auth key".to_string(),
            })
    }
}

fn login_key_body() -> serde_json::Value {
    serde_json::json!({
        "capabilities": { "devices": { "create": {
            "reusable": false,
            "ephemeral": false,
            "preauthorized": true,
        } } },
        "expirySeconds": LOGIN_KEY_TTL_SECS,
        "description": "CC-Panes one-time login",
    })
}

/// 设备 id 拼进 URL 路径：只放行字母数字，杜绝路径穿越。
fn is_device_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 64 && value.chars().all(|c| c.is_ascii_alphanumeric())
}

fn request_failure(error: reqwest::Error) -> TailscaleServeError {
    // reqwest 的错误信息可能带 URL，但不带请求头（令牌在 Authorization 里）
    TailscaleServeError::Failed {
        detail: truncate(&error.without_url().to_string()),
    }
}

fn api_failure(status: u16, body: &str) -> TailscaleServeError {
    if status == 401 || status == 403 {
        return TailscaleServeError::ApiUnauthorized { status };
    }
    let message = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| value.get("message")?.as_str().map(str::to_string))
        .unwrap_or_else(|| body.to_string());
    TailscaleServeError::Failed {
        detail: truncate(&format!("Tailscale API {status}: {message}")),
    }
}

#[cfg(test)]
mod tests {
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
                get(move || async move { Json(serde_json::json!({ "httpsEnabled": https })) })
                    .patch(move |Json(body): Json<serde_json::Value>| async move {
                        log.lock().unwrap().push(format!("settings {body}"));
                        Json(serde_json::json!({ "httpsEnabled": true }))
                    }),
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
}
