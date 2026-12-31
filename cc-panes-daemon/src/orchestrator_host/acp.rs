//! S14 ACP runs on the process runtime, never on the short-lived term runtime.
//! The public bridge retains its existing authentication and mobile contract.
use super::surface::HostSeed;
use axum::{
    body::{to_bytes, Body},
    extract::{Path, Request, State},
    http::{header, HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use cc_panes_api::acp_bridge_routes::{self as api, AcpBridgeHost, CreateChatBody, DesktopAction};
use cc_panes_core::{
    events::NoopEmitter,
    services::{
        acp_chat_service::prepared::PreparedEngine,
        acp_engine::{self, AcpEngineInfo},
        AcpChatService, AcpChatSnapshot, SettingsService, UserPrompt,
    },
    utils::{AppError, AppPaths, AppResult},
};
use cc_panes_orchestrator::{service::AppState, token::OrchestratorToken};
use futures_util::future::BoxFuture;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::runtime::Handle;
use tower::ServiceExt;

struct Host {
    service: Arc<AcpChatService>,
    runtime: Handle,
    paths: Arc<AppPaths>,
    session: OrchestratorToken,
    bridge: OrchestratorToken,
    settings: Arc<SettingsService>,
    prepared_engines: bool,
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .filter(|v| !v.is_empty())
}

impl AcpBridgeHost for Host {
    fn authorize(&self, request: &mut Request) -> bool {
        let Some(token) = bearer(request.headers()) else {
            return false;
        };
        if self.bridge.matches(token) {
            return true;
        }
        if self.session.matches(token) {
            request.headers_mut().remove(api::ORIGIN_HEADER);
            return true;
        }
        false
    }

    fn runtime(&self) -> Handle {
        self.runtime.clone()
    }

    fn service(&self) -> Option<Arc<AcpChatService>> {
        Some(self.service.clone())
    }

    fn engines(&self) -> BoxFuture<'static, AppResult<Vec<AcpEngineInfo>>> {
        let paths = self.paths.clone();
        let prepared = self.prepared_engines;
        let config_path = self.settings.config_path().to_path_buf();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let mut engines: Vec<_> = acp_engine::resolved_engines(&paths)
                    .into_iter()
                    .filter(|engine| engine.id != "codex")
                    .map(|engine| {
                        let desktop = acp_engine::desktop_required(&engine.id);
                        let available = if desktop {
                            PreparedEngine::resolve(prepared, &engine.id, &paths, &config_path)
                                .is_some()
                        } else {
                            cc_cli_adapters::resolve_executable(&engine.executable).is_ok()
                        };
                        AcpEngineInfo {
                            available,
                            requirement: match (desktop, available) {
                                (true, false) => "Desktop launch required".to_string(),
                                (true, true) => {
                                    "Locally prepared adapter, no automatic login".to_string()
                                }
                                _ => engine.requirement,
                            },
                            id: engine.id,
                            label: engine.label,
                            launch_profile_cli: None,
                        }
                    })
                    .collect();
                engines.sort_by_key(|entry| !entry.available);
                engines
            })
            .await
            .map_err(|e| AppError::from(e.to_string()))
        })
    }

    fn start(
        &self,
        chat_id: String,
        request: CreateChatBody,
    ) -> BoxFuture<'static, AppResult<AcpChatSnapshot>> {
        let paths = self.paths.clone();
        let service = self.service.clone();
        let prepared = self.prepared_engines;
        let config_path = self.settings.config_path().to_path_buf();
        let force_acp = self.settings.get_settings().agent_chat.codex_force_acp;
        Box::pin(async move {
            let cwd = api::validate_cwd(&request.cwd)?;
            let id = request.engine_id.trim();
            let meta = request
                .resume_acp_session_id
                .as_deref()
                .map(|session| service.chat_launch_meta(session));
            let resumed = meta.as_ref().and_then(|m| m.launch_profile_id.as_deref());
            if request.uses_launch_profile(resumed) {
                return Err(AppError::coded(
                    "ACP_DESKTOP_REQUIRED",
                    "The selected engine or launch profile requires the desktop",
                ));
            }
            if acp_engine::desktop_required(id) {
                // Native desktop routing has priority. Never replay a failed
                // local launch through it, or give a remote request an
                // automatic approval policy for a prepared adapter.
                if !prepared
                    || request
                        .auto_approve_kinds
                        .as_ref()
                        .is_some_and(|k| !k.is_empty())
                {
                    return Err(AppError::coded(
                        "ACP_DESKTOP_REQUIRED",
                        "Desktop launch required",
                    ));
                }
                let engine = id.to_owned();
                let local_paths = paths.clone();
                let adapter = tokio::task::spawn_blocking(move || {
                    PreparedEngine::resolve(prepared, &engine, &local_paths, &config_path)
                })
                .await
                .map_err(|e| AppError::from(e.to_string()))?
                .ok_or_else(|| {
                    AppError::coded("ACP_DESKTOP_REQUIRED", "Desktop launch required")
                })?;
                return adapter
                    .start(
                        &service,
                        &paths,
                        chat_id,
                        cwd,
                        request.resume_acp_session_id,
                    )
                    .await;
            }
            let use_acp = id == "codex-app-server"
                && meta
                    .as_ref()
                    .and_then(|m| m.engine_id.as_deref())
                    .map_or(force_acp, |engine| engine == "codex");
            let engine_id = if use_acp { "codex" } else { id }.to_owned();
            let caller = chat_id.clone();
            let mut spec = tokio::task::spawn_blocking(move || {
                let engine = acp_engine::engine_spec(&paths, &engine_id)?;
                let mut spec = acp_engine::resolve_engine_launch(&engine, &cwd)?;
                spec.mcp_servers = acp_engine::ccpanes_mcp_servers(&paths, &caller);
                Ok::<_, AppError>(spec)
            })
            .await
            .map_err(|e| AppError::from(e.to_string()))??;
            spec.auto_approve_kinds = request.auto_approve_kinds.unwrap_or_default();
            spec.resume_acp_session_id = request.resume_acp_session_id;
            service.start(Arc::new(NoopEmitter), chat_id, spec).await
        })
    }
}

impl Host {
    async fn desktop(&self, id: String, action: DesktopAction) -> AppResult<Value> {
        let service = &self.service;
        match action {
            DesktopAction::Start { launch } => {
                if id.starts_with("bot-") || id.starts_with("auto-") || id.starts_with("mobile-") {
                    return Err(AppError::coded("ACP_BAD_REQUEST", "Reserved chat id"));
                }
                let after = service.last_event_seq(&id);
                let snapshot = self.start(id, launch).await?;
                let mut envelope = api::chat_envelope(service, snapshot);
                envelope["replayAfter"] = json!(after);
                return Ok(envelope);
            }
            DesktopAction::Get => {
                return Ok(match service.snapshot(&id).await {
                    Some(snapshot) => api::chat_envelope(service, snapshot),
                    None => Value::Null,
                })
            }
            DesktopAction::Prompt { blocks, prompt_id } => {
                let user = UserPrompt::new(prompt_id, "desktop");
                if !service.has_prompt(&id, &user.prompt_id) {
                    service.prompt_from(&id, blocks, user).await?;
                }
            }
            DesktopAction::Steer { blocks, prompt_id } => {
                let user = UserPrompt::new(prompt_id, "desktop");
                return Ok(json!(service.steer(&id, blocks, user).await?));
            }
            DesktopAction::Goal { goal } => {
                let user = UserPrompt::new(None, "desktop");
                return Ok(json!(service.goal(&id, goal, user).await?));
            }
            DesktopAction::Rewind { request } => {
                return Ok(json!(service.rewind(&id, request).await?));
            }
            DesktopAction::Undo { edit } => service.undo_file_edit(&id, edit).await?,
            DesktopAction::ActiveIn { cwd } => {
                let path = std::path::Path::new(&cwd);
                let busy = service.list_live_chats().await.iter().any(|chat| {
                    matches!(
                        chat.status,
                        cc_panes_core::services::AcpChatPhase::Generating
                            | cc_panes_core::services::AcpChatPhase::Starting
                    ) && (std::path::Path::new(&chat.cwd).starts_with(path)
                        || path.starts_with(&chat.cwd))
                });
                return Ok(json!(busy || service.has_background_tools_in(path).await));
            }
            DesktopAction::Stop => service.stop(&id).await?,
            DesktopAction::Cancel => service.cancel(&id).await?,
            DesktopAction::Mode { mode_id } => service.set_mode(&id, mode_id).await?,
            DesktopAction::Model { model_id } => service.set_model(&id, model_id).await?,
            DesktopAction::Config { config_id, value } => {
                service.set_config_option(&id, config_id, value).await?
            }
            DesktopAction::Approvals { kinds } => service.set_auto_approve(&id, kinds).await?,
            DesktopAction::Permission {
                request_key,
                option_id,
            } => {
                service
                    .respond_permission(&id, request_key, option_id)
                    .await?
            }
            DesktopAction::Elicitation {
                request_key,
                response,
            } => {
                service
                    .respond_elicitation(&id, request_key, response)
                    .await?
            }
        }
        Ok(json!({"ok":true}))
    }
}

async fn desktop_action(
    State(host): State<Arc<Host>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(action): Json<DesktopAction>,
) -> Response {
    if !bearer(&headers).is_some_and(|token| host.bridge.matches(token)) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let runtime = host.runtime.clone();
    match runtime
        .spawn(async move { host.desktop(id, action).await })
        .await
    {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(error)) => api::app_error_response(error),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn capability(State(host): State<Arc<Host>>, headers: HeaderMap) -> Response {
    if bearer(&headers).is_some_and(|token| host.bridge.matches(token)) {
        Json(json!({"daemonAcp":true})).into_response()
    } else {
        StatusCode::UNAUTHORIZED.into_response()
    }
}

pub(super) fn router(
    seed: &HostSeed,
    state: &AppState,
    service: Arc<AcpChatService>,
    fallback: Router,
) -> Router {
    let host = Arc::new(Host {
        service,
        runtime: seed.acp_runtime.clone(),
        paths: seed.app_paths.clone(),
        session: state.token.clone(),
        bridge: state.bridge_token.clone(),
        settings: seed.settings.clone(),
        prepared_engines: seed.acp_enabled && seed.prepared_engines,
    });
    let desktop = Router::new()
        .route("/desktop", get(capability))
        .route("/desktop/{id}", post(desktop_action))
        .with_state(host.clone());
    let local = api::router(host.clone()).merge(desktop);
    let control = seed.control.clone();
    Router::new().fallback(move |request: Request| {
        let (local, desktop, host) = (local.clone(), fallback.clone(), host.clone());
        let available = control.providers().primary_bridge().is_some();
        async move { select_route(host, request, local, desktop, available).await }
    })
}

async fn select_route(
    host: Arc<Host>,
    mut request: Request,
    local: Router,
    desktop: Router,
    available: bool,
) -> Response {
    if !host.authorize(&mut request) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    // Terminal tabs belong to the desktop window; only it can reopen one in place.
    if request.uri().path().starts_with("/sessions/") {
        return if available {
            desktop.oneshot(request).await.unwrap()
        } else {
            let body = json!({"code": "WINDOW_UNAVAILABLE",
                "message": "The CC-Panes window is not open"});
            (StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response()
        };
    }
    // Service-owned sessions have their own admission and approval paths.
    // A raw chat request cannot act as a bot or an automation.
    if request.method() != Method::GET && request.method() != Method::HEAD {
        if let Some(id) = request
            .uri()
            .path()
            .strip_prefix("/chats/")
            .and_then(|rest| rest.split('/').next())
        {
            let Ok(id) = urlencoding::decode(id) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            if id.starts_with("bot-") || id.starts_with("auto-") {
                return StatusCode::FORBIDDEN.into_response();
            }
        }
    }
    // The mobile list includes chats that must remain on the native desktop.
    // A slow or missing desktop cannot hide the daemon's own live chats.
    if available && request.method() == Method::GET && request.uri().path() == "/chats" {
        let mut rows = serde_json::to_value(host.service.list_live_chats().await)
            .unwrap_or_else(|_| json!([]));
        if let Ok(Ok(reply)) =
            tokio::time::timeout(std::time::Duration::from_secs(2), desktop.oneshot(request)).await
        {
            if reply.status().is_success() {
                if let Ok(bytes) = to_bytes(reply.into_body(), 10 * 1024 * 1024).await {
                    if let (Some(local), Ok(remote)) = (
                        rows.as_array_mut(),
                        serde_json::from_slice::<Vec<Value>>(&bytes),
                    ) {
                        for row in remote {
                            if !local.iter().any(|entry| entry["chatId"] == row["chatId"]) {
                                local.push(row);
                            }
                        }
                        local.sort_by_key(|row| {
                            std::cmp::Reverse(row["updatedAt"].as_i64().unwrap_or(0))
                        });
                    }
                }
            }
        }
        return Json(rows).into_response();
    }
    // Existing local-only profiles and native confirmation calls stay on the
    // desktop. No fallback or replay once a launch has been attempted.
    if available {
        let path = request.uri().path();
        if request.method() == Method::POST && path == "/chats" {
            let (parts, body) = request.into_parts();
            let Ok(bytes) = to_bytes(body, 10 * 1024 * 1024).await else {
                return StatusCode::PAYLOAD_TOO_LARGE.into_response();
            };
            let needs_desktop =
                serde_json::from_slice::<CreateChatBody>(&bytes).is_ok_and(|body| {
                    acp_engine::desktop_required(body.engine_id.trim())
                        || body.uses_launch_profile(
                            body.resume_acp_session_id
                                .as_deref()
                                .and_then(|id| host.service.chat_launch_meta(id).launch_profile_id)
                                .as_deref(),
                        )
                });
            request = Request::from_parts(parts, Body::from(bytes));
            if needs_desktop {
                return desktop.oneshot(request).await.unwrap();
            }
        } else if let Some(id) = path
            .strip_prefix("/chats/")
            .or_else(|| path.strip_prefix("/ws/"))
            .and_then(|rest| rest.split('/').next())
        {
            let Ok(id) = urlencoding::decode(id) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            if host.service.snapshot(&id).await.is_none()
                && (!path.starts_with("/ws/") || host.service.last_event_seq(&id) == 0)
            {
                return desktop.oneshot(request).await.unwrap();
            }
        }
    }
    local.oneshot(request).await.unwrap()
}
