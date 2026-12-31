//! Native launch adapter. Both hosts use the same REST, replay and permission handlers.
use axum::{
    extract::{Path, Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use cc_panes_api::acp_bridge_routes::{self as bridge, AcpBridgeHost, CreateChatBody};
pub use cc_panes_api::acp_bridge_routes::{request_origin, ORIGIN_HEADER};
use cc_panes_core::services::{acp_engine::AcpEngineInfo, AcpChatService, AcpChatSnapshot};
use cc_panes_core::utils::AppResult;
use futures_util::future::BoxFuture;
use std::sync::Arc;
use tauri::{AppHandle, Manager};

use super::bridge_auth::BridgeCredentials;

pub struct AcpBridgeState {
    creds: BridgeCredentials,
    app: AppHandle,
}

impl AcpBridgeState {
    pub fn new(creds: BridgeCredentials, app: AppHandle) -> Self {
        Self { creds, app }
    }
}

pub fn router(state: AcpBridgeState) -> Router {
    let state = Arc::new(state);
    let sessions = Router::new()
        .route(
            "/sessions/{session_id}/switch-profile",
            post(switch_profile),
        )
        .with_state(state.clone());
    bridge::router(state).merge(sessions)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwitchProfileBody {
    launch_profile_id: String,
}

fn switch_error(status: StatusCode, code: &str, message: &str) -> Response {
    let body = serde_json::json!({"code": code, "message": message});
    (status, Json(body)).into_response()
}

/// 主窗口的回包 → HTTP：成功原样回，做不了的一律 409（旧会话还在）。
fn switch_reply(data: &str) -> Response {
    match serde_json::from_str::<serde_json::Value>(data) {
        Ok(reply) if reply["ok"] == true => Json(reply).into_response(),
        Ok(reply) => switch_error(
            StatusCode::CONFLICT,
            reply["code"].as_str().unwrap_or("SWITCH_FAILED"),
            reply["message"].as_str().unwrap_or("switch failed"),
        ),
        Err(_) => switch_error(
            StatusCode::BAD_GATEWAY,
            "SWITCH_FAILED",
            "unreadable reply from the desktop window",
        ),
    }
}

/// 手机给在跑的终端会话换运行配置：标签在主窗口里，由它原位重开，标签 id 与布局不变。
async fn switch_profile(
    State(state): State<Arc<AcpBridgeState>>,
    Path(session_id): Path<String>,
    mut request: Request,
) -> Response {
    use super::orchestrator_service::ports::{FrontendQueryError, OrchestratorUi, TauriUi};
    if !state.creds.authorize(&mut request) {
        return switch_error(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "Invalid token");
    }
    let body = match axum::body::to_bytes(request.into_body(), 64 * 1024).await {
        Ok(bytes) => serde_json::from_slice::<SwitchProfileBody>(&bytes).ok(),
        Err(_) => None,
    };
    let Some(profile) = body
        .map(|body| body.launch_profile_id.trim().to_string())
        .filter(|id| !id.is_empty())
    else {
        return switch_error(
            StatusCode::BAD_REQUEST,
            "BAD_REQUEST",
            "launchProfileId is required",
        );
    };
    let no_window = || {
        switch_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "WINDOW_UNAVAILABLE",
            "The CC-Panes window is not open",
        )
    };
    let (Some(orchestrator), Some(ccchan)) = (
        state
            .app
            .try_state::<Arc<super::orchestrator_service::OrchestratorService>>(),
        state
            .app
            .try_state::<Arc<crate::ccchan_service::CCChanService>>(),
    ) else {
        return no_window();
    };
    let ui = TauriUi::new(
        state.app.clone(),
        orchestrator.pending_queries(),
        ccchan.inner().clone(),
    );
    let ui: &dyn OrchestratorUi = &ui;
    match cc_panes_orchestrator::service::switch_launch_profile_in_frontend(
        ui,
        &session_id,
        &profile,
    )
    .await
    {
        Ok(data) => switch_reply(&data),
        // 窗口可能还在处理：不能说「没有改动」。
        Err(FrontendQueryError::Timeout) => switch_error(
            StatusCode::GATEWAY_TIMEOUT,
            "SWITCH_TIMEOUT",
            "The CC-Panes window did not answer in time",
        ),
        Err(error) => {
            tracing::warn!(
                session_id,
                ?error,
                "switch launch profile: no reply from window"
            );
            no_window()
        }
    }
}

impl AcpBridgeHost for AcpBridgeState {
    fn authorize(&self, request: &mut Request) -> bool {
        self.creds.authorize(request)
    }

    fn runtime(&self) -> tokio::runtime::Handle {
        tauri::async_runtime::handle().inner().clone()
    }

    fn service(&self) -> Option<Arc<AcpChatService>> {
        self.app
            .try_state::<Arc<AcpChatService>>()
            .map(|state| state.inner().clone())
    }

    fn engines(&self) -> BoxFuture<'static, AppResult<Vec<AcpEngineInfo>>> {
        let app = self.app.clone();
        Box::pin(async move { crate::commands::list_acp_engines(app.state(), app.state()).await })
    }

    fn start(
        &self,
        chat_id: String,
        body: CreateChatBody,
    ) -> BoxFuture<'static, AppResult<AcpChatSnapshot>> {
        let app = self.app.clone();
        Box::pin(async move {
            crate::commands::start_acp_chat(
                app.clone(),
                app.state(),
                app.state(),
                app.state(),
                app.state(),
                app.state(),
                chat_id,
                body.engine_id,
                body.cwd,
                body.resume_acp_session_id,
                body.auto_approve_kinds,
                None,
                None,
                body.launch_profile_id,
            )
            .await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_reply_maps_to_http() {
        assert_eq!(
            switch_reply(r#"{"ok":true,"tabId":"t"}"#).status(),
            StatusCode::OK
        );
        assert_eq!(
            switch_reply(r#"{"ok":false,"code":"NO_CONVERSATION","message":"x"}"#).status(),
            StatusCode::CONFLICT
        );
        assert_eq!(switch_reply("oops").status(), StatusCode::BAD_GATEWAY);
    }
}
