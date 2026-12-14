//! daemon 私有 API 上与宿主有关的路由（daemon token 鉴权，不在编排监听上）。

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::{json, Value};

use crate::server::{authorize, DaemonConfig};

/// `POST /api/orchestrator/handover`（docs/123 §3.3 第 1 步）：请求 daemon 交出宿主身份。
/// 立即返回；daemon 按 §3.3 排空、退役、释放，并在保持期内不再申请，请求方从
/// `/api/daemon/status` 的 `orchestrator` 字段观察进度。
pub async fn handover(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    authorize(&headers, config.token())?;
    config.orchestrator().host_link().request_handover();
    let detail = config.orchestrator().host_link().detail();
    Ok(Json(json!({ "accepted": true, "orchestrator": detail })))
}
