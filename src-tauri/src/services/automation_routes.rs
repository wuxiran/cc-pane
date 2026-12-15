//! Bind the existing desktop bridge credentials to the shared automation router.
use crate::services::{bridge_auth::BridgeCredentials, AutomationService};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

pub fn router(creds: BridgeCredentials, app: AppHandle) -> axum::Router {
    let service = app.state::<Arc<AutomationService>>().inner().clone();
    cc_panes_api::automation_routes::router(service, move |request| creds.authorize(request))
}
