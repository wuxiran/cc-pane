//! Send desktop-owned tools through the same control registry that accepted the
//! desktop's hello. Each call targets one primary and is never retried here.
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

use cc_panes_api::control::{codes, ToolSurface, UiError, UiReply};
use cc_panes_orchestrator::service::host_surface::{
    check_forwarded_call, desktop_not_running_text, forward_deadline, ForwardError, ForwardFuture,
    UiToolCall, UiToolFuture, UiToolHost,
};
use cc_panes_orchestrator::service::{AppState, McpSurface};

use crate::orchestrator_control::OrchestratorControl;
use crate::ui_provider::UiCallRequest;

pub(super) struct ForwardingDesktopTools(pub Arc<OrchestratorControl>);

impl ForwardingDesktopTools {
    async fn send(
        &self,
        state: &AppState,
        call: UiToolCall,
        cancel: Option<CancellationToken>,
    ) -> Result<String, ForwardError> {
        let tool = call.tool.clone();
        let refused = |reason: String| {
            ForwardError::Tool(
                UiError::new(codes::UI_TOOL_NOT_FORWARDABLE, reason).tool_error_text(&tool),
            )
        };
        check_forwarded_call(&tool, call.surface).map_err(refused)?;
        if let Some(text) = super::bots::execute(
            state,
            &call,
            self.0.providers().primary_instance().is_some(),
        )
        .await?
        {
            return Ok(text);
        }
        let deadline = forward_deadline(&tool, &call.args)
            .ok_or_else(|| refused("no forwarding deadline for this tool".into()))?;
        let offline = (tool == "trigger_notification").then(|| call.args.clone());
        let request = UiCallRequest {
            tool: tool.clone(),
            surface: match call.surface {
                McpSurface::Core => ToolSurface::Core,
                McpSurface::Full => ToolSurface::Full,
            },
            args: call.args,
            caller_launch_id: call.caller_launch_id,
            caller_bot_id: call.caller_bot_id,
            deadline,
            cancel,
        };
        match self.0.providers().forward(request).await {
            Ok(UiReply::Text(text)) => Ok(text),
            Ok(UiReply::ToolError(text)) => Err(ForwardError::Tool(text)),
            Ok(UiReply::Failed(error)) if error.code == codes::UI_TOOL_INVALID_PARAMS => {
                Err(ForwardError::InvalidParams(error.message))
            }
            Err(error) if error.code == codes::DESKTOP_NOT_RUNNING => {
                // Only a definite no-provider result can be queued. Never replay an
                // operation whose outcome is unknown after a disconnect.
                if let Some(args) = offline {
                    use cc_panes_orchestrator::mcp::params_session::McpTriggerNotificationParams;
                    use cc_panes_orchestrator::service::{
                        host_surface::INVALID_PARAMS_PREFIX, io_tools::mcp_trigger_notification,
                    };
                    let params: McpTriggerNotificationParams = serde_json::from_value(args)
                        .map_err(|e| {
                            ForwardError::InvalidParams(format!("{INVALID_PARAMS_PREFIX}{e}"))
                        })?;
                    return Ok(mcp_trigger_notification(
                        &super::notices::DaemonNotifier(self.0.clone()),
                        params.into(),
                    ));
                }
                Err(ForwardError::Tool(desktop_not_running_text(&tool)))
            }
            Ok(UiReply::Failed(error)) | Err(error) => {
                Err(ForwardError::Tool(error.tool_error_text(&tool)))
            }
        }
    }
}

impl UiToolHost for ForwardingDesktopTools {
    fn forward<'a>(
        &'a self,
        state: &'a AppState,
        call: UiToolCall,
        cancel: Option<CancellationToken>,
    ) -> ForwardFuture<'a> {
        Box::pin(self.send(state, call, cancel))
    }

    fn call<'a>(&'a self, state: &'a AppState, call: UiToolCall) -> UiToolFuture<'a> {
        Box::pin(async move {
            self.send(state, call, None)
                .await
                .map_err(|error| match error {
                    ForwardError::Tool(text) | ForwardError::InvalidParams(text) => text,
                })
        })
    }
}
