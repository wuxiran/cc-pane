//! 生产环境的 [`WorkbenchEnvironment`]：会话上下文查 launch_history + TaskBinding，
//! 实时状态由调用方注入（daemon 模式下终端状态在 daemon，src-tauri 用 `TerminalBackend` 取）。
use super::state::LiveSessionStatus;
use super::{BindingContext, SessionContext, SessionHistory, WorkbenchEnvironment};
use crate::models::task_binding::TaskBindingRole;
use crate::models::{
    ReadAgentTranscriptParams, TranscriptMessage, TranscriptRole, MAX_TRANSCRIPT_LIMIT,
};
use crate::repository::SessionIndexRepository;
use crate::services::read_agent_transcript;
use crate::services::terminal_service::SessionStatusInfo;
use crate::services::{LaunchHistoryService, TaskBindingService};
use std::collections::HashMap;
use std::sync::Arc;

/// 取全部会话终端状态的函数。
pub type StatusSource = Arc<dyn Fn() -> Vec<SessionStatusInfo> + Send + Sync>;

pub struct StandardWorkbenchEnvironment {
    launch_history: Arc<LaunchHistoryService>,
    bindings: Arc<TaskBindingService>,
    session_index: Arc<SessionIndexRepository>,
    statuses: StatusSource,
}

impl StandardWorkbenchEnvironment {
    pub fn new(
        launch_history: Arc<LaunchHistoryService>,
        bindings: Arc<TaskBindingService>,
        session_index: Arc<SessionIndexRepository>,
        statuses: StatusSource,
    ) -> Self {
        Self {
            launch_history,
            bindings,
            session_index,
            statuses,
        }
    }
}

fn non_empty(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// 从转录里数用户轮数、取第一句与最后一句。`complete` = 转录从头读到了，第一句可信。
pub(super) fn history_from_messages(
    messages: &[TranscriptMessage],
    complete: bool,
) -> SessionHistory {
    let users: Vec<&TranscriptMessage> = messages
        .iter()
        .filter(|message| message.role == TranscriptRole::User && !message.text.trim().is_empty())
        .collect();
    SessionHistory {
        first_prompt: if complete {
            users.first().and_then(|message| non_empty(&message.text))
        } else {
            None
        },
        last_prompt: users.last().and_then(|message| non_empty(&message.text)),
        user_turns: users.len() as i64,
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
        let launch_id = launch
            .as_ref()
            .map(|record| record.project_id.clone())
            .filter(|id| !id.is_empty());
        Some(SessionContext {
            cli_tool,
            project_path,
            workspace_name,
            resume_id,
            binding,
            launch_id,
        })
    }

    /// 第一句话的来源按可信度：转录（从头读到的）→ 会话索引 → 启动记录。
    fn session_history(&self, session_id: &str, context: &SessionContext) -> SessionHistory {
        let mut history = SessionHistory::default();
        if let Some(resume) = context.resume_id.as_deref().filter(|id| !id.is_empty()) {
            let result = read_agent_transcript(ReadAgentTranscriptParams {
                cli_tool: context.cli_tool.clone(),
                resume_session_id: resume.to_string(),
                cwd: (!context.project_path.is_empty()).then(|| context.project_path.clone()),
                limit: Some(MAX_TRANSCRIPT_LIMIT),
                offset_from_end: None,
                before_message_id: None,
            });
            if result.error_code.is_none() {
                history = history_from_messages(&result.messages, !result.has_earlier);
            }
            if history.first_prompt.is_none() {
                history.first_prompt = self
                    .session_index
                    .get_sessions_by_ids(&[resume.to_string()])
                    .ok()
                    .and_then(|entries| entries.into_iter().next())
                    .and_then(|entry| non_empty(&entry.first_prompt));
            }
        }
        if history.first_prompt.is_none() {
            history.first_prompt = self
                .launch_history
                .find_by_pty_session_id(session_id)
                .ok()
                .flatten()
                .and_then(|record| record.last_prompt)
                .and_then(|prompt| non_empty(&prompt));
        }
        history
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
                        source: info.status_source,
                    },
                )
            })
            .collect()
    }
}
