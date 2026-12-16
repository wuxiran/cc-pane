//! Bearer 鉴权与统一的错误响应。

use super::*;

pub(crate) fn authorize(
    headers: &HeaderMap,
    token: &str,
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    let expected = format!("Bearer {token}");
    let authorized = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == expected);

    if authorized {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "code": "UNAUTHORIZED",
                "message": "Invalid or missing Bearer token"
            })),
        ))
    }
}

pub(super) fn json_error(
    status: StatusCode,
    code: &str,
    message: impl Into<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        status,
        Json(serde_json::json!({
            "code": code,
            "message": message.into()
        })),
    )
}

pub(super) fn json_error_with_params(
    status: StatusCode,
    code: &str,
    message: impl Into<String>,
    params: serde_json::Value,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        status,
        Json(serde_json::json!({
            "code": code,
            "message": message.into(),
            "params": params,
        })),
    )
}

pub(super) fn internal_error(
    error: impl std::fmt::Display,
) -> (StatusCode, Json<serde_json::Value>) {
    json_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "INTERNAL_ERROR",
        error.to_string(),
    )
}

pub(super) fn app_error(error: AppError) -> (StatusCode, Json<serde_json::Value>) {
    let status = match &error {
        AppError::NotFound(_) => StatusCode::NOT_FOUND,
        AppError::Message { .. } if error.code().is_some() => StatusCode::BAD_REQUEST,
        AppError::Message { .. } => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let body = serde_json::to_value(&error).unwrap_or_else(|_| {
        serde_json::json!({
            "code": "INTERNAL_ERROR",
            "message": "Failed to serialize daemon error"
        })
    });
    (status, Json(body))
}

pub(super) fn not_found(message: impl Into<String>) -> (StatusCode, Json<serde_json::Value>) {
    json_error(StatusCode::NOT_FOUND, "NOT_FOUND", message.into())
}

pub(super) fn not_found_from_error(
    error: impl std::fmt::Display,
) -> (StatusCode, Json<serde_json::Value>) {
    not_found(error.to_string())
}
