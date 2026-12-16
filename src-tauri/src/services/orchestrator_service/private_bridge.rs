//! The authenticated desktop-only listener for an auto-mode control connection.
//! It never publishes a manifest, opens the public port or drives orchestration.
use std::sync::Arc;

use axum::{
    extract::{DefaultBodyLimit, Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    Router,
};
use cc_panes_api::control::{BridgeEndpoint, BRIDGE_ROLE_HEADER};
use cc_panes_orchestrator::service::transport_router::{mount_bridge_routes, BridgeSubRouters};
use tauri::{AppHandle, Manager};
use tokio::sync::oneshot;

use super::{lifecycle, OrchestratorService};
use crate::services::{bridge_auth::BridgeCredentials, HeavyJobGateState, OrchestratorToken};

/// Dropping the sender closes the listener, including on the reconnect path.
pub(crate) struct PrivateBridge {
    pub endpoint: BridgeEndpoint,
    _stop: oneshot::Sender<()>,
}

#[derive(Clone)]
struct Credentials {
    private: OrchestratorToken,
    session: OrchestratorToken,
    bridge: OrchestratorToken,
}

pub(crate) fn start(app: &AppHandle) -> std::io::Result<PrivateBridge> {
    let gate = app.state::<Arc<HeavyJobGateState>>().inner().clone();
    let service = app.state::<Arc<OrchestratorService>>();
    let creds = Credentials {
        private: lifecycle::generate_token().into(),
        session: service.shared_token(),
        bridge: service.bridge_token.clone(),
    };
    let routes = lifecycle::desktop_bridge_routes(
        app.clone(),
        BridgeCredentials::new(creds.session.clone(), creds.bridge.clone()),
        gate.clone(),
    );
    let bridge = serve(creds, routes)?;
    crate::services::heavy_job_routes::spawn_reaper(&gate);
    Ok(bridge)
}

fn serve(creds: Credentials, routes: BridgeSubRouters) -> std::io::Result<PrivateBridge> {
    let listener = lifecycle::bind_non_inheritable_listener(([127, 0, 0, 1], 0).into())?;
    let endpoint = BridgeEndpoint {
        url: format!("http://{}", listener.local_addr()?),
        token: creds.private.current(),
    };
    let app = mount_bridge_routes(Router::new(), routes)
        .layer(middleware::from_fn_with_state(creds, authorize))
        .layer(DefaultBodyLimit::max(10 * 1024 * 1024));
    let (stop, stopped) = oneshot::channel();
    tokio::spawn(async move {
        let server = axum::serve(listener, app).with_graceful_shutdown(async move {
            let _ = stopped.await;
        });
        if let Err(error) = server.await {
            tracing::warn!(%error, "desktop private bridge stopped");
        }
    });
    Ok(PrivateBridge {
        endpoint,
        _stop: stop,
    })
}

/// The public and private listeners may belong to different hosts with different
/// tokens. Restore the same caller class under the local handles. Child routers
/// still enforce BridgeCredentials and the heavy-job gate still only accepts sessions.
async fn authorize(State(creds): State<Credentials>, mut request: Request, next: Next) -> Response {
    let headers = request.headers_mut();
    let valid = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|candidate| !candidate.is_empty() && creds.private.matches(candidate));
    if !valid {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let token = match headers
        .remove(BRIDGE_ROLE_HEADER)
        .as_ref()
        .map(HeaderValue::as_bytes)
    {
        Some(b"proxy") => creds.bridge.current(),
        Some(b"session") => creds.session.current(),
        _ => return StatusCode::UNAUTHORIZED.into_response(),
    };
    let Ok(mut bearer) = HeaderValue::from_str(&format!("Bearer {token}")) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    bearer.set_sensitive(true);
    headers.insert(header::AUTHORIZATION, bearer);
    next.run(request).await
}

#[cfg(test)]
#[path = "private_bridge_tests.rs"]
mod tests;
