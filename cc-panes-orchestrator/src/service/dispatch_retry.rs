//! Failed dispatches must re-enter durable dispatch, not bypass it with a bare PTY.
use super::*;
use cc_panes_core::models::TaskDispatchMode;
use serde_json::{json, Value};

#[derive(Default)]
pub struct RetryGate(Mutex<HashSet<String>>);

pub struct RetryClaim<'a> {
    gate: &'a RetryGate,
    id: String,
}

impl RetryGate {
    pub fn enter(&self, id: &str) -> Result<RetryClaim<'_>, String> {
        let mut active = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !active.insert(id.to_owned()) {
            return Err("This task is already being retried".into());
        }
        Ok(RetryClaim {
            gate: self,
            id: id.to_owned(),
        })
    }
}
impl Drop for RetryClaim<'_> {
    fn drop(&mut self) {
        self.gate
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

pub const RETRY_PATH: &str = "/api/retry-dispatched-task";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RetryRequest {
    pub binding_id: String,
}

pub async fn handle_retry(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<RetryRequest>,
) -> (StatusCode, Json<Value>) {
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"Invalid or missing Bearer token"})),
        );
    }
    let _claim = match state.retry_gate.enter(&request.binding_id) {
        Ok(claim) => claim,
        Err(error) => return (StatusCode::CONFLICT, Json(json!({"error":error}))),
    };
    match McpToolHandler::new(state.clone())
        .retry_binding(&request.binding_id)
        .await
    {
        Ok(binding) => (StatusCode::OK, Json(json!(binding))),
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({"error":error}))),
    }
}

fn validate_retry_workspace(
    launch: &McpLaunchTaskParams,
    workspaces: &WorkspaceService,
) -> Result<(), String> {
    let Some(name) = launch.workspace_name.as_deref() else {
        return Ok(());
    };
    let workspace = workspaces.get_workspace(name)?;
    if !workspace
        .projects
        .iter()
        .any(|project| normalize_path(&project.path) == normalize_path(&launch.project_path))
    {
        return Err(format!(
            "Original workspace '{name}' no longer contains this project"
        ));
    }
    Ok(())
}

impl McpToolHandler {
    pub async fn retry_binding(&self, binding_id: &str) -> Result<TaskBinding, String> {
        let service = &self.state.task_binding_service;
        let original = service
            .get(binding_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Task binding no longer exists".to_string())?;
        let launch = retry_params(&original)?;
        refuse_while_workflow_claim_outstanding(&self.state, &original)?;
        validate_retry_workspace(&launch, &self.state.workspace_service)?;
        if let Some(previous_id) = original
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.pointer("/ui/retryBindingId"))
            .and_then(Value::as_str)
        {
            if let Some(previous) = service.get(previous_id).map_err(|e| e.to_string())? {
                if previous.status != TaskBindingStatus::Failed {
                    return Ok(previous);
                }
            }
        }
        // This path assigns fresh task/binding/session identities and performs
        // the normal runtime/profile resolution, readiness and MCP environment setup.
        let response = self
            .run_durable_dispatch(launch, Extensions::default())
            .await;
        let receipt: Value = serde_json::from_str(&response).map_err(|_| response.clone())?;
        let next_id = receipt
            .get("bindingId")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("Task retry failed: {response}"))?;
        let next = service
            .get(next_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Retried task binding is unavailable".to_string())?;
        let next = service
            .update_patch(next_id, json!({"metadata":{"ui":{"retryOf":binding_id}}}))
            .unwrap_or_else(|error| {
                warn!(%error, next_id, "retry launched but child annotation failed");
                next
            });
        // A metadata failure after launch must not encourage an accidental second
        // execution: return the live child and let normal state sync reconcile it.
        if let Err(error) = service.update_patch(
            binding_id,
            json!({"metadata":{"ui":{
                "retriedAt":chrono::Utc::now().timestamp_millis(), "retryBindingId":next_id
            }}}),
        ) {
            warn!(%error, binding_id, "retry launched but parent annotation failed");
        }
        Ok(next)
    }
}

/// docs/123 S4 review round 4: a stamped (enforced-lease) workflow child whose own
/// claim is still `claimed` without a receipt (e.g. a storage error before the
/// workflow settled it) may still be released and re-dispatched by recovery, so a
/// manual retry now could run the task twice. Refused only while that exact claim
/// is outstanding; once it is settled, released or re-claimed the child retries as
/// an ordinary failure. Unstamped children never reach the lookup.
pub fn refuse_while_workflow_claim_outstanding(
    state: &AppState,
    binding: &TaskBinding,
) -> Result<(), String> {
    let stamped = binding
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.pointer("/workflowTask/leaseEpoch"))
        .is_some();
    if !stamped {
        return Ok(());
    }
    let workflows = state
        .late_services
        .workflow
        .get()
        .ok_or("The workflow service is not ready; retry this workflow task later")?;
    if workflows
        .retry_blocked_by_outstanding_claim(binding)
        .map_err(|error| error.to_string())?
    {
        return Err(
            "This workflow task's claim is still unsettled; retry it after the workflow settles it"
                .into(),
        );
    }
    Ok(())
}

fn retry_params(binding: &TaskBinding) -> Result<McpLaunchTaskParams, String> {
    if binding.status != TaskBindingStatus::Failed {
        return Err("Only failed tasks can be retried".into());
    }
    // docs/123 S4: a fenced or orphaned workflow child is the workflow's to
    // re-dispatch; a manual retry here would race it and run the task twice.
    if cc_panes_core::services::is_workflow_recovery_owned(binding) {
        return Err(
            "This workflow task is being recovered by its workflow; it cannot be retried by hand"
                .into(),
        );
    }
    let envelope = dispatch_envelope_from_binding(binding)?;
    let (prompt, resume_id, fork_session_id) = match envelope.mode {
        TaskDispatchMode::Prompt => (binding.prompt.clone(), None, None),
        TaskDispatchMode::Resume => (None, envelope.resume_id.clone(), None),
        // A failed fork never produced a usable child: fork the same source again.
        TaskDispatchMode::Fork => {
            // The source ID is the task's identity. Without it a retry would silently become
            // a brand-new prompt task that has none of the source conversation.
            let source = envelope
                .fork_session_id
                .clone()
                .filter(|id| cc_cli_adapters::is_valid_fork_session_id(id.trim()))
                .ok_or("The original fork task has no source session to fork again")?;
            (binding.prompt.clone(), None, Some(source))
        }
    };
    if prompt
        .as_deref()
        .or(resume_id.as_deref())
        .or(fork_session_id.as_deref())
        .is_none_or(|value| value.trim().is_empty())
    {
        return Err("The original task has no prompt, resume or fork identity".into());
    }
    if envelope.binding_id.as_deref() != Some(binding.id.as_str()) {
        return Err("The original dispatch envelope does not match this task".into());
    }
    serde_json::from_value(json!({
        "projectPath":envelope.project_path, "workspaceName":envelope.workspace_name,
        "cliTool":envelope.resolved_cli_tool, "profileId":envelope.profile_id,
        "runtimeKind":envelope.runtime_kind, "cwd":envelope.cwd,
        "modelId":envelope.model_id, "effort":envelope.effort,
        "permissionMode":envelope.permission_mode,
        "providerId":envelope.provider_id, "providerAccountId":envelope.provider_account_id,
        "providerSelection":envelope.provider_selection,
        "parentBindingId":envelope.parent_binding_id,
        // Never replay parentSessionId as an explicit parent: the parent binding is stable (its
        // current session is resolved from it), and without one the session was attribution only
        // (caller PTY). It travels in `inherited_attribution` so retry never registers a leader
        // for it (docs/121 2.8b).
        "title":binding.title, "prompt":prompt, "resumeId":resume_id,
        "forkSessionId":fork_session_id,
        "placement":"beside"
    }))
    .map(|mut params: McpLaunchTaskParams| {
        // The retry has no caller identity; keep the original dispatcher (tab, chat, title).
        params.inherited_parent_tab_id = envelope.parent_tab_id.clone();
        params.inherited_attribution =
            super::dispatch_attribution::InheritedAttribution::from_envelope(&envelope);
        params.dispatch_origin = Some(cc_panes_core::models::TaskDispatchOrigin::Retry);
        params
    })
    .map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "dispatch_retry_tests.rs"]
mod tests;
