//! Resolve the native desktop service lazily. The router may precede setup.
use super::BotMeshService;
use crate::services::bridge_auth::BridgeCredentials;
use cc_panes_orchestrator::mesh_routes as shared;
use std::sync::Arc;
use tauri::{AppHandle, Manager};

#[derive(Clone)]
pub struct MeshRouteState {
    creds: BridgeCredentials,
    app: AppHandle,
}

impl MeshRouteState {
    pub fn new(creds: BridgeCredentials, app: AppHandle) -> Self {
        Self { creds, app }
    }
}

pub fn router(state: MeshRouteState) -> axum::Router {
    shared::router(shared::MeshRouteState {
        runtime: tauri::async_runtime::handle().inner().clone(),
        authorize: Arc::new(move |request| state.creds.authorize(request)),
        service: Arc::new(move || {
            state
                .app
                .try_state::<Arc<BotMeshService>>()
                .map(|svc| svc.shared())
        }),
    })
}
