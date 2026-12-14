//! 生产环境的 [`WorkbenchEnvironment`]：会话上下文查 launch_history + TaskBinding，
//! 实时状态由调用方注入（daemon 模式下终端状态在 daemon，src-tauri 用 `TerminalBackend` 取）。
use super::state::LiveSessionStatus;
use super::{BindingContext, SessionContext, WorkbenchEnvironment};
use crate::models::task_binding::TaskBindingRole;
use crate::services::terminal_service::SessionStatusInfo;
use crate::services::{LaunchHistoryService, TaskBindingService};
use std::collections::HashMap;
use std::sync::Arc;

/// 取全部会话终端状态的函数。
pub type StatusSource = Arc<dyn Fn() -> Vec<SessionStatusInfo> + Send + Sync>;

pub struct StandardWorkbenchEnvironment {
    launch_history: Arc<LaunchHistoryService>,
    bindings: Arc<TaskBindingService>,
    statuses: StatusSource,
}

impl StandardWorkbenchEnvironment {
    pub fn new(
        launch_history: Arc<LaunchHistoryService>,
        bindings: Arc<TaskBindingService>,
        statuses: StatusSource,
    ) -> Self {
        Self {
            launch_history,
            bindings,
            statuses,
        }
    }
}

/// 普通 shell（不跑 agent CLI）的 cli_tool 取值：不建任务（docs/118 §4）。
pub fn is_agent_cli(cli_tool: &str) -> bool {
    let tool = cli_tool.trim();
    !tool.is_empty() && !matches!(tool, "none" | "shell" | "terminal")
}

impl WorkbenchEnvironment for StandardWorkbenchEnvironment {
    fn session_context(&self, session_id: &str) -> Option<SessionContext> {
        let binding = self.bindings.find_by_session_id(session_id).ok().flatten();
        let launch = self
            .launch_history
            .find_by_pty_session_id(session_id)
            .ok()
            .flatten();
        let cli_tool = launch
            .as_ref()
            .map(|record| record.cli_tool.clone())
            .or_else(|| binding.as_ref().map(|binding| binding.cli_tool.clone()))?;
        if !is_agent_cli(&cli_tool) {
            return None;
        }
        let project_path = launch
            .as_ref()
            .map(|record| record.project_path.clone())
            .or_else(|| binding.as_ref().map(|binding| binding.project_path.clone()))
            .unwrap_or_default();
        let workspace_name = launch
            .as_ref()
            .and_then(|record| record.workspace_name.clone())
            .or_else(|| {
                binding
                    .as_ref()
                    .and_then(|binding| binding.workspace_name.clone())
            });
        let resume_id = launch
            .as_ref()
            .and_then(|record| record.resume_session_id.clone())
            .or_else(|| {
                binding
                    .as_ref()
                    .and_then(|binding| binding.resume_id.clone())
            });
        let binding = binding.map(|binding| {
            let parent = binding
                .parent_id
                .as_deref()
                .and_then(|parent| self.bindings.get(parent).ok().flatten());
            BindingContext {
                id: binding.id.clone(),
                title: binding.title.clone(),
                is_worker: binding.role == TaskBindingRole::Worker,
                parent_binding_id: binding.parent_id.clone(),
                parent_session_id: parent.and_then(|parent| parent.session_id),
                todo_id: binding.todo_id.clone(),
            }
        });
        Some(SessionContext {
            cli_tool,
            project_path,
            workspace_name,
            resume_id,
            binding,
        })
    }

    fn live_statuses(&self) -> HashMap<String, LiveSessionStatus> {
        (self.statuses)()
            .into_iter()
            .map(|info| {
                (
                    info.session_id.clone(),
                    LiveSessionStatus {
                        status: info.status,
                        exit_code: info.exit_code,
                        updated_at_ms: info.updated_at,
                        tool_name: info.current_tool_name,
                    },
                )
            })
            .collect()
    }
}
