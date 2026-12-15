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

use super::{gate::InflightGate, manifest};
use cc_panes_core::{
    models::orchestration_lease::LeaseFence, services::LeaseService,
    utils::orchestrator_manifest_lifecycle,
};
use cc_panes_orchestrator::token::OrchestratorToken;
use std::sync::Arc;

pub(super) struct Rotation {
    pub service: Arc<LeaseService>,
    pub fence: LeaseFence,
    pub identity: manifest::HostIdentity,
    pub token: OrchestratorToken,
    pub gate: Arc<InflightGate>,
    pub data_dir: std::path::PathBuf,
    pub serial: parking_lot::Mutex<()>,
}

impl Rotation {
    pub(super) fn apply(&self, epoch: i64) -> anyhow::Result<bool> {
        let _serial = self.serial.lock();
        let Some(_admitted) = self.gate.enter() else {
            return Ok(false);
        };
        if self.fence.epoch != epoch || !self.service.holds_fence(&self.fence)? {
            return Ok(false);
        }
        let next = manifest::generate_token();
        if !orchestrator_manifest_lifecycle::rotate_token_for_owner(
            &self.data_dir,
            &next,
            Some((self.identity.pid, self.identity.started_at)),
        )? {
            return Ok(false);
        }
        self.token.replace(next);
        Ok(true)
    }
}

#[derive(serde::Deserialize)]
pub struct RotateRequest {
    epoch: i64,
}

/// Private daemon API only. Do not return a bearer credential over this route.
pub async fn rotate(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Json(request): Json<RotateRequest>,
) -> Result<StatusCode, (StatusCode, Json<Value>)> {
    authorize(&headers, config.token())?;
    let owner = config.orchestrator().host_link().rotation.read().clone();
    let conflict = || {
        (
            StatusCode::CONFLICT,
            Json(json!({"error":"orchestrator host changed"})),
        )
    };
    let Some(owner) = owner else {
        return Err(conflict());
    };
    match tokio::task::spawn_blocking(move || owner.apply(request.epoch)).await {
        Ok(Ok(true)) => Ok(StatusCode::NO_CONTENT),
        Ok(Ok(false)) => Err(conflict()),
        _ => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":"could not persist orchestrator rotation"})),
        )),
    }
}
