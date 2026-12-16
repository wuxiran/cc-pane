//! daemon 自身的路由：健康检查、状态、停机、临时凭据。

use super::*;

impl DaemonConfig {
    fn keep_awake_status(&self) -> Option<KeepAwakeStatus> {
        self.inner
            .keep_awake
            .lock()
            .as_ref()
            .map(|service| service.status())
    }

    pub fn status(&self) -> DaemonStatus {
        let session_count = self
            .inner
            .terminal_backend
            .get_all_status()
            .map(|sessions| sessions.len())
            .unwrap_or(0);
        DaemonStatus {
            status: "ok".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            binary_sha256: cc_panes_core::utils::binary_identity::current_binary_sha256()
                .map(str::to_owned),
            pid: std::process::id(),
            addr: self.inner.addr.to_string(),
            started_at: self.inner.started_at,
            session_count,
            desktop_client_count: self.desktop_client_count(),
            claims_supported: true,
            keep_awake: self.keep_awake_status(),
            capabilities: {
                let mut caps = vec![
                    DAEMON_CAPABILITY_ORCHESTRATOR_HOST.to_string(),
                    TerminalDaemonClient::IDLE_SHUTDOWN_CAPABILITY.into(),
                ];
                if self.orchestrator().heavy.get().is_some() {
                    caps.push(cc_panes_core::services::heavy_job_wire::OWNER_CAPABILITY.into());
                }
                if self.web.get().is_some() {
                    // v1 too: an older desktop may still delegate; the grant applies either way.
                    caps.push(cc_panes_core::services::web_companion::CAPABILITY.into());
                    caps.push(cc_panes_core::services::web_companion::LEGACY_CAPABILITY.into());
                }
                if crate::shared_mcp_owner::active(self) {
                    caps.push(cc_panes_core::services::shared_mcp_owner::CAPABILITY.into());
                }
                caps
            },
            orchestrator: Some(self.inner.orchestrator.host_link().detail()),
        }
    }
}

pub(super) async fn health(State(config): State<DaemonConfig>) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
        service: "cc-panes-daemon".to_string(),
        pid: std::process::id(),
        started_at: config.inner.started_at,
    })
}

pub(super) async fn status(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<DaemonStatus>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    Ok(Json(config.status()))
}

pub(super) async fn shutdown_if_idle(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<ShutdownResponse>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let accepted = config.shutdown_if_idle(caller_instance(&headers).as_deref());
    Ok(Json(ShutdownResponse { accepted }))
}

pub(super) fn stopping() -> (StatusCode, Json<serde_json::Value>) {
    json_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "DAEMON_STOPPING",
        "Terminal daemon is shutting down",
    )
}

pub(super) async fn shutdown(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<ShutdownResponse>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    config.request_shutdown();
    Ok(Json(ShutdownResponse { accepted: true }))
}

pub(super) async fn set_temporary_ssh_password(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Json(req): Json<TemporarySshPasswordRequest>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let machine_id = req.machine_id.trim();
    if machine_id.is_empty() || machine_id.len() > 256 {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "INVALID_MACHINE_ID",
            "machineId must contain between 1 and 256 bytes",
        ));
    }
    if req.password.is_empty() || req.password.len() > 16 * 1024 {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "INVALID_SSH_PASSWORD",
            "password must contain between 1 and 16384 bytes",
        ));
    }
    config
        .inner
        .ssh_credential_service
        .store_temporary_password(machine_id, &req.password);
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn set_temporary_provider_secrets(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Json(req): Json<TemporaryProviderSecretsRequest>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let valid = req.entries.len() <= 256
        && req.entries.iter().all(|(key, value)| {
            !key.trim().is_empty() && key.len() <= 1024 && value.len() <= 256 * 1024
        });
    if !valid {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "INVALID_PROVIDER_SECRETS",
            "entries must contain at most 256 named values",
        ));
    }
    let Some(store) = config.inner.provider_secrets.lock().clone() else {
        return Err(json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "PROVIDER_SECRETS_UNAVAILABLE",
            "this daemon has no provider secret store",
        ));
    };
    store.set_temporary(req.entries);
    Ok(StatusCode::NO_CONTENT)
}
