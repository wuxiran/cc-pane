//! S14. A single mesh actor owns all accepted turns for the lifetime of this daemon.
//! The eligible term merely supplies an authenticated front door and a weak DB handle.
use std::sync::Arc;

use axum::http::{header::AUTHORIZATION, Method};
use cc_panes_core::{
    events::EventEmitter,
    repository::Database,
    services::{
        bot_service::{BotRuntime, BOTS_CHANGED_EVENT},
        device_client::DeviceDirectory,
        device_service::DEVICES_FILE,
        BotMeshService, BotService, DeviceService, DeviceTokenService, SshMachineService,
    },
};
use cc_panes_orchestrator::{
    bot_operations as ops,
    mesh_routes::{self, MeshRouteState},
    service::{
        host_surface::{
            forwarded_params, handover_tool_error_text, AdmissionKind, ForwardError, UiToolCall,
        },
        AppState,
    },
};
use serde_json::Value;

use super::surface::HostSeed;

/// ACP events carry chat content. Only a content-free configuration invalidation
/// may cross the public orchestrator event channel.
struct BotEvents(Arc<dyn EventEmitter>);

impl EventEmitter for BotEvents {
    fn emit(&self, name: &str, _payload: Value) -> anyhow::Result<()> {
        if name == BOTS_CHANGED_EVENT {
            self.0.emit(name, Value::Null)?;
        }
        Ok(())
    }
}

pub(super) fn for_term(seed: &HostSeed, db: &Arc<Database>) -> Option<Arc<BotMeshService>> {
    if !seed.bots_enabled {
        return None;
    }
    let mesh = seed.bots.get_or_init(|| {
        let runtime = BotRuntime {
            runtime: seed.acp_runtime.clone(),
            events: Arc::new(BotEvents(seed.events.clone())),
            prepare_dsh: None,
        };
        let acp = seed.shared_acp();
        let data = seed.app_paths.data_dir();
        let bots = Arc::new(BotService::new(
            data.join("bots"),
            acp.clone(),
            seed.app_paths.clone(),
        ));
        let ssh = Arc::new(
            SshMachineService::new(data.join("ssh-machines.json"), seed.ssh_credentials.clone())
                .following_disk(std::time::Duration::from_secs(1)),
        );
        #[cfg(test)]
        let tokens = Arc::new(cc_panes_core::services::MemoryDeviceTokenStore::default());
        #[cfg(not(test))]
        let tokens = Arc::new(cc_panes_core::services::KeyringDeviceTokenStore::default());
        let devices = Arc::new(
            DeviceService::new(
                data.join(DEVICES_FILE),
                tokens,
                ssh,
                seed.terminal_service.ssh_connection_service(),
            )
            .following_desktop(),
        );
        let mesh = BotMeshService::new(
            runtime,
            bots,
            acp,
            Arc::new(DeviceDirectory::follower(devices)),
            Arc::new(DeviceTokenService::in_data_dir(data)),
        );
        mesh.set_hosted_work(seed.daemon.hosted_work());
        Arc::new(mesh)
    });
    mesh.peers().attach(db);
    Some(mesh.clone())
}

pub(super) fn routes(state: &AppState, seed: &HostSeed) -> Option<axum::Router> {
    use axum::{
        extract::Request,
        middleware::{self, Next},
    };
    let mesh = state.host.get::<Arc<BotMeshService>>()?.clone();
    let session = state.token.clone();
    let bridge = state.bridge_token.clone();
    let control = seed.control.clone();
    let native_bots = mesh.bots().clone();
    let primary = bridge.clone();
    let public = session.clone();
    let routes = mesh_routes::router(MeshRouteState {
        runtime: mesh.runtime(),
        service: Arc::new(move || Some(mesh.clone())),
        authorize: Arc::new(move |request| {
            let Some(token) = request
                .headers()
                .get(AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|auth| auth.strip_prefix("Bearer "))
                .filter(|s| !s.is_empty())
            else {
                return false;
            };
            if bridge.matches(token) {
                return true;
            }
            // The CLI bearer is not a user authorisation for policy or permission changes.
            if !session.matches(token)
                || request.method() == Method::PATCH
                || request
                    .uri()
                    .path()
                    .trim_end_matches('/')
                    .ends_with("/permission")
            {
                return false;
            }
            request.headers_mut().remove("x-ccpanes-origin");
            true
        }),
    });
    Some(
        routes.layer(middleware::from_fn(move |request: Request, next: Next| {
            let session = public.clone();
            let bridge = primary.clone();
            let control = control.clone();
            let path = request.uri().path().split('/').collect::<Vec<_>>();
            let local = match path.as_slice() {
                ["", "bots", id, "messages", ..] => Some(*id),
                ["", "contacts", "local", id, "messages", ..] => Some(*id),
                ["", "contacts", "local", id, "permission"] => Some(*id),
                _ => None,
            };
            let native = local.is_some_and(|id| {
                // Only a confirmed web bridge can send privileged interactions.
                let Some(token) = request
                    .headers()
                    .get(AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.strip_prefix("Bearer "))
                else {
                    return false;
                };
                !token.is_empty()
                    && bridge.matches(token)
                    && control.providers().primary_bridge().is_some()
                    && native_bots.get(id).is_ok_and(|bot| {
                        cc_panes_core::services::acp_engine::desktop_required(&bot.engine_id)
                    })
            });
            async move {
                if native {
                    super::bridge_proxy::native_mesh(control, session, bridge, request).await
                } else {
                    next.run(request).await
                }
            }
        })),
    )
}

pub(super) async fn execute(
    state: &AppState,
    call: &UiToolCall,
    desktop_connected: bool,
) -> Result<Option<String>, ForwardError> {
    let Some(mesh) = state.host.get::<Arc<BotMeshService>>().cloned() else {
        return Ok(None);
    };
    let tool = call.tool.as_str();
    if !matches!(
        tool,
        "create_bot" | "update_bot" | "get_bot" | "list_contacts" | "message_contact"
    ) {
        return Ok(None);
    }
    // These tools were exempt while they only ran on the desktop. The daemon
    // must admit its own actions before changing files or accepting a message.
    let _guard = state
        .host_surface
        .admission()
        .enter(AdmissionKind::Write)
        .ok_or_else(|| ForwardError::Tool(handover_tool_error_text(tool)))?;
    let changed = || {
        let _ = state.ui.emit_json(BOTS_CHANGED_EVENT, "null".into());
    };
    let bots = mesh.bots().clone();
    macro_rules! params {
        () => {
            forwarded_params(call.args.clone())
                .map_err(ForwardError::InvalidParams)?
                .0
        };
    }
    let result = match tool {
        "create_bot" => ops::create_bot(Some(bots), params!(), changed).await,
        "update_bot" => {
            ops::update_bot(
                Some(bots),
                params!(),
                changed,
                call.caller_bot_id.as_deref(),
            )
            .await
        }
        "get_bot" => ops::get_bot(Some(bots), params!()),
        "list_contacts" => ops::list_contacts(Some(mesh), params!()).await,
        "message_contact" => {
            let params: cc_panes_orchestrator::service::mesh_tools::McpMessageContactParams =
                params!();
            // A relay from a desktop-owned turn must keep that desktop's trace
            // and policy. Claude and DSH targets need native desktop preparation.
            if let Some(caller) = &call.caller_bot_id {
                // Never clear a remote trace just because the desktop link dropped.
                if !bots.is_running_here(caller).await {
                    return Ok(None);
                }
            } else if desktop_connected
                && params
                    .device
                    .as_deref()
                    .is_none_or(|id| matches!(id.trim(), "" | "local"))
                && bots.find(&params.bot).is_some_and(|b| {
                    cc_panes_core::services::acp_engine::desktop_required(&b.engine_id)
                })
            {
                return Ok(None);
            }
            ops::message_contact(Some(mesh), params, call.caller_bot_id.clone()).await
        }
        _ => return Ok(None),
    };
    Ok(Some(result))
}
