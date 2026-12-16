//! 设备 HTTP 调用：唯一的鉴权、超时、错误分类入口。

use std::time::Duration;

use serde_json::Value;

use crate::models::DeviceEndpoint;
use crate::utils::AppError;

const CALL_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug)]
pub enum DeviceHttpError {
    Unreachable(String),
    Unauthorized,
    /// 对端回了 `{code,message}` 的错误体（或别的非 2xx）。
    Status(u16, Option<String>, String),
}

impl std::fmt::Display for DeviceHttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(message) => write!(f, "unreachable: {message}"),
            Self::Unauthorized => write!(f, "device token rejected"),
            Self::Status(status, _, message) => write!(f, "HTTP {status}: {message}"),
        }
    }
}

impl DeviceHttpError {
    pub fn into_app_error(self) -> AppError {
        match self {
            Self::Unreachable(message) => AppError::coded(
                "MESH_PEER_UNREACHABLE",
                format!("Peer is unreachable: {message}"),
            ),
            Self::Unauthorized => AppError::coded(
                "MESH_PEER_UNAUTHORIZED",
                "The other computer rejected the saved device token; pair again",
            ),
            Self::Status(status, code, message) => AppError::coded(
                code.as_deref().unwrap_or("MESH_PEER_ERROR"),
                format!("Peer answered HTTP {status}: {message}"),
            ),
        }
    }

    /// 对端在线但不支持组网（旧版本 / headless 服务端没有 orchestrator）。
    pub fn unsupported(&self) -> bool {
        matches!(self, Self::Status(404 | 405, _, _))
            || matches!(self, Self::Status(503, Some(code), _) if code == "ACP_HOST_UNAVAILABLE")
    }
}

/// 设备流量共用一个客户端（连接池复用）；超时按请求设。一律不走系统代理
/// （回环 / tailnet / 局域网都会被代理带偏）。
pub fn shared_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .no_proxy()
            // 只为一次快照里的并发请求复用连接，不留到下次轮询。
            .pool_idle_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_default()
    })
}

async fn read_response(response: reqwest::Response) -> Result<Value, DeviceHttpError> {
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(DeviceHttpError::Unauthorized);
    }
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        let parsed = serde_json::from_str::<Value>(&text).ok();
        let code = parsed
            .as_ref()
            .and_then(|v| v.get("code")?.as_str().map(str::to_string));
        let message = parsed
            .as_ref()
            .and_then(|v| v.get("message")?.as_str().map(str::to_string))
            .unwrap_or_else(|| text.chars().take(300).collect());
        return Err(DeviceHttpError::Status(status.as_u16(), code, message));
    }
    // 旧版本对未知 /api 路径回 SPA 的 HTML：当成不支持。
    serde_json::from_str(&text).map_err(|_| {
        DeviceHttpError::Status(
            404,
            None,
            "The device does not support this API".to_string(),
        )
    })
}

pub async fn request(
    endpoint: &DeviceEndpoint,
    method: reqwest::Method,
    path: &str,
    body: Option<&Value>,
    timeout: Duration,
) -> Result<Value, DeviceHttpError> {
    let mut request = shared_client()
        .request(method, format!("{}{path}", endpoint.base_url))
        .timeout(timeout);
    if let Some(token) = &endpoint.token {
        request = request.bearer_auth(token);
    }
    if let Some(body) = body {
        request = request.json(body);
    }
    let response = request
        .send()
        .await
        .map_err(|error| DeviceHttpError::Unreachable(error.to_string()))?;
    read_response(response).await
}

pub async fn get(endpoint: &DeviceEndpoint, path: &str) -> Result<Value, DeviceHttpError> {
    request(endpoint, reqwest::Method::GET, path, None, CALL_TIMEOUT).await
}

pub async fn post(
    endpoint: &DeviceEndpoint,
    path: &str,
    body: &Value,
) -> Result<Value, DeviceHttpError> {
    request(
        endpoint,
        reqwest::Method::POST,
        path,
        Some(body),
        CALL_TIMEOUT,
    )
    .await
}
