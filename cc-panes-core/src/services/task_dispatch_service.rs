use cc_cli_adapters::CliToolRegistry;

use crate::models::{
    CliTool, TaskDispatchEnvelope, TaskDispatchMcpCapability, TaskDispatchMode, TaskDispatchPlan,
    TaskDispatchRequest, TASK_DISPATCH_ENVELOPE_VERSION,
};

/// Plans cross-CLI task dispatches from the registered adapter capabilities.
///
/// This deliberately does not use the CLI's MCP support as a launch gate: a
/// target without MCP can still receive its initial task prompt and execute it.
pub struct TaskDispatchService {
    registry: CliToolRegistry,
}

impl TaskDispatchService {
    pub fn with_builtin_adapters() -> Self {
        Self {
            registry: CliToolRegistry::with_builtin_adapters(),
        }
    }

    pub fn plan(&self, request: TaskDispatchRequest) -> Result<TaskDispatchPlan, String> {
        if request
            .prompt
            .as_deref()
            .is_some_and(|prompt| prompt.trim().is_empty())
        {
            return Err("prompt cannot be empty".to_string());
        }
        if request
            .resume_id
            .as_deref()
            .is_some_and(|resume_id| resume_id.trim().is_empty())
        {
            return Err("resumeId cannot be empty".to_string());
        }

        let resume_id = request
            .resume_id
            .as_deref()
            .map(str::trim)
            .filter(|resume_id| !resume_id.is_empty())
            .map(str::to_string);
        let fork_session_id = request
            .fork_session_id
            .as_deref()
            .map(str::trim)
            .map(str::to_string);
        if let Some(id) = fork_session_id.as_deref() {
            if !cc_cli_adapters::is_valid_fork_session_id(id) {
                return Err("forkSessionId is not a valid session ID".to_string());
            }
        }
        // A fork may carry a prompt (the first message of the new branch); a resume may not.
        let mode = match (&request.prompt, &resume_id, &fork_session_id) {
            (_, Some(_), Some(_)) => {
                return Err("resumeId and forkSessionId are mutually exclusive".to_string())
            }
            (_, None, Some(_)) => TaskDispatchMode::Fork,
            (Some(_), None, None) => TaskDispatchMode::Prompt,
            (None, Some(_), None) => TaskDispatchMode::Resume,
            (Some(_), Some(_), None) => {
                return Err("prompt and resumeId are mutually exclusive".to_string())
            }
            (None, None, None) => {
                return Err("must provide prompt, resumeId or forkSessionId".to_string())
            }
        };

        let requested_cli_tool = request
            .cli_tool
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.to_ascii_lowercase());
        let resolved_cli_tool = requested_cli_tool
            .clone()
            .unwrap_or_else(|| "claude".to_string());
        let cli_tool = CliTool::from_id(&resolved_cli_tool).ok_or_else(|| {
            format!(
                "Unknown cliTool '{}'; expected one of {}",
                resolved_cli_tool,
                self.known_tool_ids().join(", ")
            )
        })?;
        let adapter = self.registry.get(&resolved_cli_tool).ok_or_else(|| {
            format!(
                "CLI tool '{}' is not registered for task dispatch",
                resolved_cli_tool
            )
        })?;
        let capabilities = adapter.capabilities();
        if mode == TaskDispatchMode::Resume && !capabilities.supports_resume {
            return Err(format!(
                "CLI tool '{}' does not support resume dispatch",
                resolved_cli_tool
            ));
        }
        if mode == TaskDispatchMode::Fork {
            if !cc_cli_adapters::supports_session_fork(&resolved_cli_tool) {
                return Err(format!(
                    "CLI tool '{}' does not support fork dispatch (supported: claude, codex)",
                    resolved_cli_tool
                ));
            }
            // SSH conversations live on the remote host; the fork launch cannot reach them yet.
            if request
                .runtime_kind
                .as_deref()
                .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("ssh"))
            {
                return Err("fork dispatch is not supported over SSH yet".to_string());
            }
        }
        let mcp_supported = capabilities.supports_mcp;
        // project_path is an identity (including SSH URIs and WSL proxy paths).
        // Resolve an omitted cwd only after the orchestrator selects the runtime.
        let cwd = request
            .cwd
            .as_deref()
            .map(|cwd| resolve_dispatch_cwd(&request.project_path, Some(cwd)))
            .transpose()?;
        dispatch_permission_yolo_mode(request.permission_mode.as_deref())?;

        Ok(TaskDispatchPlan {
            cli_tool,
            envelope: TaskDispatchEnvelope {
                version: TASK_DISPATCH_ENVELOPE_VERSION,
                task_id: uuid::Uuid::new_v4().to_string(),
                binding_id: None,
                requested_cli_tool,
                resolved_cli_tool,
                project_path: request.project_path,
                workspace_name: clean_optional(request.workspace_name),
                profile_id: clean_optional(request.profile_id),
                runtime_kind: clean_optional(request.runtime_kind),
                cwd,
                permission_mode: clean_optional(request.permission_mode),
                model_id: clean_optional(request.model_id),
                effort: clean_optional(request.effort),
                provider_id: clean_optional(request.provider_id),
                provider_account_id: clean_optional(request.provider_account_id),
                provider_selection: clean_optional(request.provider_selection),
                mode,
                resume_id,
                fork_session_id,
                skill_delivery_modes: adapter.skill_delivery_modes(),
                mcp: TaskDispatchMcpCapability {
                    supported: mcp_supported,
                    can_control_orchestration: mcp_supported,
                    can_report_result: adapter.can_report_task_result(),
                },
                parent_binding_id: clean_optional(request.parent_binding_id),
                parent_session_id: clean_optional(request.parent_session_id),
                parent_tab_id: clean_optional(request.parent_tab_id),
                origin: None,
                parent_chat_id: None,
                parent_title: None,
                restored_from_binding_id: None,
            },
        })
    }

    fn known_tool_ids(&self) -> Vec<&str> {
        self.registry
            .list_tools()
            .into_iter()
            .map(|tool| tool.id.as_str())
            .collect()
    }
}

impl Default for TaskDispatchService {
    fn default() -> Self {
        Self::with_builtin_adapters()
    }
}

/// Dispatch works in the registered project unless the caller explicitly chooses
/// another absolute directory. Runtime-specific existence/conversion is core-owned.
pub fn resolve_dispatch_cwd(project_path: &str, cwd: Option<&str>) -> Result<String, String> {
    let cwd = cwd.unwrap_or(project_path).trim();
    if cwd.is_empty() || cwd.chars().any(char::is_control) {
        return Err("cwd must be a non-empty absolute directory without control characters".into());
    }
    let drive_absolute = cwd.as_bytes().get(1) == Some(&b':')
        && cwd.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && matches!(cwd.as_bytes().get(2), Some(b'/' | b'\\'));
    if !cwd.starts_with('/') && !cwd.starts_with(r"\\") && !drive_absolute {
        return Err("cwd must be an absolute directory".into());
    }
    Ok(cwd.to_string())
}

/// None inherits the launch profile. `default` only disables CC-Panes' YOLO
/// override; the CLI's own user settings remain under the user's control.
pub fn dispatch_permission_yolo_mode(mode: Option<&str>) -> Result<Option<bool>, String> {
    match mode.map(str::trim) {
        None => Ok(None),
        Some("default") => Ok(Some(false)),
        Some("bypassPermissions") => Ok(Some(true)),
        Some(_) => Err("permissionMode must be default or bypassPermissions".into()),
    }
}

fn clean_optional(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    })
}

#[cfg(test)]
#[path = "task_dispatch_service_tests.rs"]
mod tests;
