//! 手机推送登记：`POST/DELETE /api/push/register`、`GET /api/push/status`。
//!
//! 只认设备令牌（已配对的手机）：登记绑在令牌记录 id 上，令牌吊销后自动失效。

use axum::{extract::State, http::StatusCode, Extension, Json};
use serde::Deserialize;

use crate::push::store::{self, ApnsEnvironment, PushRegistration};
use crate::state::AppState;
use crate::web_auth::DeviceTokenAuth;

type ApiError = (StatusCode, Json<serde_json::Value>);

fn api_error(status: StatusCode, code: &str, message: &str) -> ApiError {
    (
        status,
        Json(serde_json::json!({"code": code, "message": message})),
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisterRequest {
    pub device_token: String,
    pub platform: String,
    pub environment: ApnsEnvironment,
    pub bundle_id: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnregisterRequest {
    pub device_token: Option<String>,
}

/// 由设备令牌解析出令牌记录 id。
async fn paired_device_id(
    state: &AppState,
    device: Option<Extension<DeviceTokenAuth>>,
) -> Result<String, ApiError> {
    let need_device = || {
        api_error(
            StatusCode::FORBIDDEN,
            "DEVICE_TOKEN_REQUIRED",
            "Push registration requires a paired device token",
        )
    };
    let Some(Extension(DeviceTokenAuth(token))) = device else {
        return Err(need_device());
    };
    let Some(tokens) = state.web_auth.device_tokens().cloned() else {
        return Err(need_device());
    };
    tokio::task::spawn_blocking(move || tokens.verify(&token).map(|record| record.id))
        .await
        .ok()
        .flatten()
        .ok_or_else(need_device)
}

fn hub_or_unavailable() -> Result<&'static std::sync::Arc<crate::push::PushHub>, ApiError> {
    crate::push::hub().ok_or_else(|| {
        api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "PUSH_UNAVAILABLE",
            "Push is not available on this server",
        )
    })
}

pub async fn register(
    State(state): State<AppState>,
    device: Option<Extension<DeviceTokenAuth>>,
    Json(request): Json<RegisterRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let device_id = paired_device_id(&state, device).await?;
    if request.platform != "ios" {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "UNSUPPORTED_PLATFORM",
            "Only platform \"ios\" is supported",
        ));
    }
    let device_token = request.device_token.trim().to_ascii_lowercase();
    if !store::valid_device_token(&device_token) || !store::valid_bundle_id(&request.bundle_id) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "INVALID_REGISTRATION",
            "deviceToken or bundleId is malformed",
        ));
    }
    let hub = hub_or_unavailable()?;
    let registration = PushRegistration {
        device_id,
        device_token,
        platform: request.platform,
        environment: request.environment,
        bundle_id: request.bundle_id,
        updated_at: chrono::Utc::now().to_rfc3339(),
    };
    let hint = store::token_hint(&registration.device_token);
    let hub = hub.clone();
    tokio::task::spawn_blocking(move || hub.store.upsert(registration))
        .await
        .map_err(|_| {
            api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "PUSH_STORE_FAILED",
                "Failed to save",
            )
        })?
        .map_err(|error| {
            tracing::warn!(%error, "push registration save failed");
            api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "PUSH_STORE_FAILED",
                "Failed to save",
            )
        })?;
    tracing::info!(token = %hint, "push registration saved");
    Ok(Json(status_body(true)))
}

pub async fn unregister(
    State(state): State<AppState>,
    device: Option<Extension<DeviceTokenAuth>>,
    body: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    let device_id = paired_device_id(&state, device).await?;
    let request: UnregisterRequest = if body.iter().all(u8::is_ascii_whitespace) {
        UnregisterRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|_| api_error(StatusCode::BAD_REQUEST, "INVALID_BODY", "Body must be JSON"))?
    };
    let hub = hub_or_unavailable()?.clone();
    let token = request
        .device_token
        .map(|token| token.trim().to_ascii_lowercase());
    let removed =
        tokio::task::spawn_blocking(move || hub.store.remove_device(&device_id, token.as_deref()))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(0);
    Ok(Json(serde_json::json!({"removed": removed})))
}

fn status_body(registered: bool) -> serde_json::Value {
    let configured = crate::push::hub().is_some_and(|hub| hub.apns_configured());
    serde_json::json!({"registered": registered, "apnsConfigured": configured})
}

/// 本机是否配了 APNs 密钥、调用方这台设备是否已登记（App 设置页据此提示）。
pub async fn status(
    State(state): State<AppState>,
    device: Option<Extension<DeviceTokenAuth>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let device_id = paired_device_id(&state, device).await?;
    let registered = crate::push::hub().is_some_and(|hub| hub.store.has_device(&device_id));
    Ok(Json(status_body(registered)))
}
