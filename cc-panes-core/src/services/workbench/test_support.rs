//! 工作台服务测试共用的假环境（多个测试文件共用）。
use super::state::LiveSessionStatus;
use super::*;
use crate::models::workbench::ListWorkbenchTasksQuery;
use crate::repository::Database;
use crate::services::terminal_service::{SessionStatus, StatusSource};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(super) struct FakeEnv {
    pub(super) contexts: Mutex<HashMap<String, SessionContext>>,
    pub(super) live: Mutex<HashMap<String, LiveSessionStatus>>,
    pub(super) histories: Mutex<HashMap<String, SessionHistory>>,
}

impl FakeEnv {
    pub(super) fn agent(&self, session: &str, cli: &str, project: &str) {
        self.contexts.lock().unwrap().insert(
            session.to_string(),
            SessionContext {
                cli_tool: cli.to_string(),
                project_path: project.to_string(),
                workspace_name: Some("ws".to_string()),
                ..Default::default()
            },
        );
    }

    pub(super) fn with_binding(&self, session: &str, binding: BindingContext) {
        let mut map = self.contexts.lock().unwrap();
        let entry = map.get_mut(session).expect("context first");
        entry.binding = Some(binding);
    }

    pub(super) fn launched_as(&self, session: &str, launch_id: &str) {
        let mut map = self.contexts.lock().unwrap();
        let entry = map.get_mut(session).expect("context first");
        entry.launch_id = Some(launch_id.to_string());
    }

    pub(super) fn history(&self, session: &str, history: SessionHistory) {
        self.histories
            .lock()
            .unwrap()
            .insert(session.to_string(), history);
    }

    pub(super) fn with_resume(&self, session: &str, resume: &str) {
        let mut map = self.contexts.lock().unwrap();
        let entry = map.get_mut(session).expect("context first");
        entry.resume_id = Some(resume.to_string());
    }

    /// 会话没了（标签关了 / kill / 重启后没恢复）。
    pub(super) fn remove_status(&self, session: &str) {
        self.live.lock().unwrap().remove(session);
    }

    pub(super) fn status(&self, session: &str, status: SessionStatus) {
        self.status_full(session, status, None, None);
    }

    /// 带状态来源（hook / 画面强弱判据）。
    pub(super) fn status_from(&self, session: &str, status: SessionStatus, source: StatusSource) {
        self.status_full(session, status, None, None);
        if let Some(live) = self.live.lock().unwrap().get_mut(session) {
            live.source = Some(source);
        }
    }

    pub(super) fn status_full(
        &self,
        session: &str,
        status: SessionStatus,
        exit_code: Option<i32>,
        tool: Option<&str>,
    ) {
        self.live.lock().unwrap().insert(
            session.to_string(),
            LiveSessionStatus {
                status,
                exit_code,
                updated_at_ms: 1_700_000_000_000,
                tool_name: tool.map(str::to_string),
                source: None,
            },
        );
    }
}

impl WorkbenchEnvironment for FakeEnv {
    fn session_context(&self, session_id: &str) -> Option<SessionContext> {
        self.contexts.lock().unwrap().get(session_id).cloned()
    }

    fn live_statuses(&self) -> HashMap<String, LiveSessionStatus> {
        self.live.lock().unwrap().clone()
    }

    fn session_history(&self, session_id: &str, _context: &SessionContext) -> SessionHistory {
        self.histories
            .lock()
            .unwrap()
            .get(session_id)
            .cloned()
            .unwrap_or_default()
    }
}

pub(super) fn service() -> (WorkbenchService, Arc<FakeEnv>) {
    let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
    let env = Arc::new(FakeEnv::default());
    let svc = WorkbenchService::new(WorkbenchRepository::new(db), env.clone());
    (svc, env)
}

pub(super) fn all() -> ListWorkbenchTasksQuery {
    ListWorkbenchTasksQuery {
        include_archived: true,
        ..Default::default()
    }
}

pub(super) fn thread_of(svc: &WorkbenchService, session: &str) -> TaskThread {
    let id = svc.task_id_of_session(session).unwrap().expect("task");
    svc.get_thread(&id).unwrap().expect("thread")
}
