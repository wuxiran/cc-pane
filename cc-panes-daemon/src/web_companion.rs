//! The companion follows a daemon generation, not a GUI or an orchestrator term.
//! Authority comes only from the saved configuration. No private request may
//! choose a binary, override the bind policy or supply a lease identity.
use crate::server::{authorize, read_manifest, DaemonConfig};
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use cc_panes_core::{
    services::{
        bot_mesh::mdns::MdnsHub,
        web_companion::{ManagedLaunch, Operation, Policy, Reply, WebChild},
        SettingsService,
    },
    utils::{AppError, AppPaths, AppResult},
};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

pub(crate) struct Owner {
    paths: Arc<AppPaths>,
    config: PathBuf,
    runtime: PathBuf,
    addr: String,
    child: WebChild,
    mesh_discovery: bool,
    closing: AtomicBool,
    state: Mutex<Lifecycle>,
}

#[derive(Default)]
struct Lifecycle {
    discovery: MdnsHub,
    manual: Option<bool>,
    active: Option<Vec<u8>>,
    retry_at: Option<Instant>,
}

pub(crate) fn install(
    config: &DaemonConfig,
    paths: Arc<AppPaths>,
    settings: Arc<SettingsService>,
    runtime: &Path,
) -> Arc<Owner> {
    let web = Arc::new(Owner {
        paths,
        config: settings.config_path().to_owned(),
        runtime: runtime.to_owned(),
        addr: config.addr().to_string(),
        child: WebChild::default(),
        // Ownership is chosen once per daemon generation. Web permissions,
        // listener address, port and manual stops are checked on every tick.
        mesh_discovery: settings
            .get_settings()
            .orchestrator
            .background
            .effective()
            .mesh_discovery,
        closing: AtomicBool::new(false),
        state: Mutex::default(),
    });
    let _ = config.web.set(web.clone());
    web
}

impl Owner {
    pub(crate) fn supervise(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                let Some(owner) = weak.upgrade() else { break };
                if owner.closing.load(Ordering::Acquire) {
                    break;
                }
                let _ = tokio::task::spawn_blocking(move || {
                    if let Err(error) = owner.execute(None) {
                        tracing::debug!(%error,"background Web companion unavailable");
                    }
                })
                .await;
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    }

    pub(crate) async fn shutdown(self: Arc<Self>) {
        self.closing.store(true, Ordering::Release);
        let _ = tokio::task::spawn_blocking(move || {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.discovery.stop();
            self.child.stop();
        })
        .await;
    }

    fn execute(&self, op: Option<Operation>) -> AppResult<Reply> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.closing.load(Ordering::Acquire) {
            return Err(AppError::from("Web companion is shutting down"));
        }
        // A missing/invalid file or a replaced daemon must never preserve an
        // outdated LAN policy. An explicit stop is valid in every state.
        let current = read_manifest(&self.runtime)
            .is_some_and(|m| m.pid == std::process::id() && m.addr == self.addr);
        let policy = Policy::read(&self.config);
        let Ok(Policy {
            auto: true,
            mesh_discovery,
            web,
        }) = policy
        else {
            *state = Lifecycle::default();
            self.child.stop();
            let settings = policy.ok().map(|s| s.web).unwrap_or_default();
            return Ok(Reply {
                managed: false,
                status: self.child.status(&settings),
                control: None,
            });
        };
        if !current {
            state.discovery.stop();
            self.child.stop();
            state.active = None;
            return Err(AppError::from("Web companion daemon was replaced"));
        }
        let policy_bytes =
            serde_json::to_vec(&web).map_err(|_| AppError::from("Invalid Web settings"))?;
        let changed = state
            .active
            .as_ref()
            .is_some_and(|old| old != &policy_bytes);
        if !web.enabled {
            state.manual = None;
            state.retry_at = None;
        } else {
            match op {
                Some(Operation::Stop {}) => state.manual = Some(false),
                Some(Operation::Attach {}) if state.manual != Some(false) => {
                    state.manual = Some(true);
                    state.retry_at = None;
                }
                Some(Operation::Start {} | Operation::Restart {}) => {
                    state.manual = Some(true);
                    state.retry_at = None;
                }
                _ => {}
            }
        }
        // Ownership already requires the dedicated background grant (Policy.auto),
        // so a saved enable is the startup request unless explicitly stopped.
        let wanted = web.enabled && state.manual.unwrap_or(true);
        if !wanted || changed || op == Some(Operation::Restart {}) {
            state.discovery.stop();
            self.child.stop();
            state.active = None;
            state.retry_at = None;
        }
        if wanted
            && (op.is_none()
                || matches!(
                    op,
                    Some(Operation::Start {} | Operation::Restart {} | Operation::Attach {})
                ))
            && !self.child.status(&web).running
            && state
                .retry_at
                .is_none_or(|deadline| Instant::now() >= deadline)
        {
            state.discovery.stop();
            state.retry_at = Some(Instant::now() + Duration::from_secs(5));
            self.child.launch(
                &self.paths,
                None,
                &web,
                true,
                Some(ManagedLaunch {
                    manifest: &self.runtime.join("daemon-manifest.json"),
                    config_path: &self.config,
                }),
            )?;
            state.active = Some(policy_bytes);
        }
        let mut status = self.child.status(&web);
        status.mesh_advertising = state.discovery.sync_background(
            self.paths.data_dir(),
            self.mesh_discovery && mesh_discovery,
            &web,
            &status,
        );
        Ok(Reply {
            managed: true,
            status,
            control: if op == Some(Operation::Control {}) {
                self.child.control_endpoint()
            } else {
                None
            },
        })
    }
}

pub(crate) async fn dispatch(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Json(operation): Json<Operation>,
) -> Result<Json<Reply>, (StatusCode, Json<Value>)> {
    authorize(&headers, config.token())?;
    let Some(owner) = config.web.get().cloned() else {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"Web companion is unavailable"})),
        ));
    };
    match tokio::task::spawn_blocking(move || owner.execute(Some(operation))).await {
        Ok(Ok(reply)) => Ok(Json(reply)),
        Ok(Err(error)) => Err((
            StatusCode::CONFLICT,
            Json(json!({"message":error.message()})),
        )),
        Err(_) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"message":"Web management interrupted"})),
        )),
    }
}
