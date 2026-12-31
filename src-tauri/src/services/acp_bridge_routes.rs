//! Native launch adapter. Both hosts use the same REST, replay and permission handlers.
use axum::{extract::Request, Router};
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
    bridge::router(Arc::new(state))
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
