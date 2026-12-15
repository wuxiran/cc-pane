//! Typed desktop / companion mutations. The host endpoint accepts only its bridge
//! bearer, never the MCP credential injected into terminal sessions.
use crate::models::task_binding::*;
use crate::models::workflow::StageSelector;
use crate::services::{TaskBindingService, WorkflowService};
use crate::utils::{orchestrator_manifest, AppError, AppResult};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

pub const WRITE_PATH: &str = "/api/internal/orchestration-write";

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", content = "input", rename_all = "camelCase")]
pub enum OrchestrationWrite {
    Create(CreateTaskBindingRequest),
    Update(String, UpdateTaskBindingRequest),
    Patch(String, Value),
    Delete(String),
    DeleteCascade(String),
    RegisterLeader(RegisterPlanLeaderRequest),
    RegisterWorker(RegisterPlanWorkerRequest),
    RegisterChild(RegisterPlanChildRequest),
    Reconcile(PlanCollaborationKey, bool),
    Approve(String, u32),
    RecordExit(String, i32),
}

fn encode(value: impl Serialize) -> AppResult<Value> {
    serde_json::to_value(value).map_err(|e| AppError::from(e.to_string()))
}

impl OrchestrationWrite {
    /// Execute only on the host. The repository checks its fence inside each write transaction.
    pub fn execute(
        self,
        bindings: &TaskBindingService,
        workflows: Option<&WorkflowService>,
        live: Option<Vec<PlanLiveSession>>,
    ) -> AppResult<Value> {
        match self {
            Self::Create(req) => encode(bindings.create(req)?),
            Self::Update(id, req) => encode(bindings.update(&id, req)?),
            Self::Patch(id, patch) => encode(bindings.update_patch(&id, patch)?),
            Self::Delete(id) => encode(bindings.delete(&id)?),
            Self::DeleteCascade(id) => encode(bindings.delete_cascade(&id)?),
            Self::RegisterLeader(req) => encode(bindings.register_plan_leader(req)?),
            Self::RegisterWorker(req) => encode(bindings.register_plan_worker(req)?),
            Self::RegisterChild(req) => encode(bindings.register_plan_child(req)?),
            Self::Reconcile(key, verbose) => {
                let live = live.ok_or_else(|| unavailable("terminal backend unavailable"))?;
                encode(bindings.reconcile_plan_collaboration(key, live, verbose)?)
            }
            Self::Approve(id, index) => encode(
                workflows
                    .ok_or_else(|| unavailable("workflow service unavailable"))?
                    .approve_stage(&id, StageSelector::Index(index), "desktop")?,
            ),
            Self::RecordExit(id, code) => encode(bindings.record_terminal_exit(&id, code)?),
        }
    }

    /// No retry or fallback to a local write: losing the reply does not prove the
    /// old host failed to commit. Re-read the manifest on the next user request.
    async fn send<T: DeserializeOwned>(self, data_dir: &Path) -> AppResult<T> {
        let path = data_dir.join(orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE);
        let raw = tokio::task::spawn_blocking(move || std::fs::read_to_string(path))
            .await
            .map_err(|_| unavailable("host manifest reader failed"))?
            .map_err(|_| unavailable("no host manifest"))?;
        let (port, token) = orchestrator_manifest::parse_bridge_endpoint(&raw)
            .filter(|(_, token)| {
                // The generic bridge reader allows a legacy session-token fallback.
                // This route must never accept that fallback.
                serde_json::from_str::<Value>(&raw)
                    .ok()
                    .is_some_and(|manifest| {
                        manifest.pointer("/bridge/token").and_then(Value::as_str)
                            == Some(token.as_str())
                    })
            })
            .ok_or_else(|| unavailable("no active host bridge"))?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|_| unavailable("could not build the host client"))?;
        let response = client
            .post(format!("http://127.0.0.1:{port}{WRITE_PATH}"))
            .bearer_auth(token)
            .json(&self)
            .send()
            .await
            .map_err(|_| unavailable("could not confirm the host write"))?;
        if !response.status().is_success() {
            if let Ok(error) = response.json::<HostError>().await {
                return Err(AppError::Message {
                    code: error.code,
                    message: error.message,
                    params: error.params,
                });
            }
            return Err(unavailable("host rejected the write"));
        }
        response
            .json()
            .await
            .map_err(|_| unavailable("could not decode the host write result"))
    }
}

#[derive(Deserialize)]
struct HostError {
    code: Option<String>,
    message: String,
    params: Option<std::collections::HashMap<String, String>>,
}

fn unavailable(reason: &str) -> AppError {
    AppError::coded("ORCHESTRATOR_HANDOVER", reason)
}

/// Retries are safe only for this idempotent exit operation.
pub async fn relay_exit(dir: &Path, session: String, code: i32) -> AppResult<bool> {
    OrchestrationWrite::RecordExit(session, code)
        .send::<Option<TaskBinding>>(dir)
        .await
        .map(|binding| binding.is_some())
}

impl TaskBindingService {
    pub async fn reconcile_from_client(
        &self,
        key: PlanCollaborationKey,
        verbose: bool,
        local: impl FnOnce() -> AppResult<Vec<PlanLiveSession>>,
    ) -> AppResult<PlanCollaboration> {
        if let Some(dir) = self.writer().proxy_dir() {
            return OrchestrationWrite::Reconcile(key, verbose).send(dir).await;
        }
        self.reconcile_plan_collaboration(key, local()?, verbose)
    }

    /// Called by UI and web adapters, never recursively by the host handler.
    pub async fn submit_write<T: DeserializeOwned>(
        &self,
        write: OrchestrationWrite,
    ) -> AppResult<T> {
        if let Some(dir) = self.writer().proxy_dir() {
            return write.send(dir).await;
        }
        serde_json::from_value(write.execute(self, None, None)?)
            .map_err(|e| AppError::from(e.to_string()))
    }
}

impl WorkflowService {
    pub async fn approve_from_desktop(
        &self,
        id: String,
        index: u32,
    ) -> AppResult<crate::models::workflow::Workflow> {
        if let Some(dir) = self.writer().proxy_dir() {
            return OrchestrationWrite::Approve(id, index).send(dir).await;
        }
        self.approve_stage(&id, StageSelector::Index(index), "desktop")
    }
}
