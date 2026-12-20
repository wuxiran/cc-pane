//! 工作台服务（docs/118）：把终端会话自动归组成「任务」，推导状态，产出 `ccpanes.task-thread/1`。
//!
//! 输入只有三条，全部来自现有结构化信号（不读终端文本，见 CLAUDE.md「会话状态只信 OSC/hook」）：
//! - [`WorkbenchService::note_prompt`]：hook `prompt-before`（用户提交了一条 prompt）
//! - [`WorkbenchService::note_session_cleared`]：hook `session-init(source=clear)`（`/clear`，确定性切段）
//! - [`WorkbenchService::note_transition`]：状态机跃迁（一轮结束 / 等输入 / 报错 / 退出）
//!
//! 输出：[`WorkbenchService::list_threads`] / [`WorkbenchService::get_thread`]，状态实时推导、不存。
pub mod digest;
mod env;
mod launches;
pub mod links;
mod ops;
mod reconcile;
pub mod schedule_rules;
pub mod schedules;
mod sent;
mod signals;
mod split;
pub mod state;
pub mod thread;
mod title;

#[cfg(test)]
mod launches_tests;
#[cfg(test)]
mod links_tests;
#[cfg(test)]
mod reconcile_tests;
#[cfg(test)]
mod schedule_rules_tests;
#[cfg(test)]
mod schedules_tests;
#[cfg(test)]
mod sent_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod thread_tests;

use crate::events::{EventEmitter, NoopEmitter};
use crate::models::workbench::{
    ListWorkbenchTasksQuery, TaskThread, WorkbenchEvent, WorkbenchState, WorkbenchTask,
    WORKBENCH_CHANGED_EVENT,
};
use crate::repository::WorkbenchRepository;
use crate::utils::{AppError, AppResult};
use chrono::{DateTime, Utc};
use state::LiveSessionStatus;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};
use thread::Snapshot;

pub use env::{is_agent_cli, StandardWorkbenchEnvironment, StatusSource};
pub use launches::EXPECTED_LAUNCH_TTL_MINUTES;
pub use title::title_from_prompt;

/// 自动建任务时标题取 prompt 前多少字（docs/118 §4）。
pub const AUTO_TITLE_CHARS: usize = 40;
/// 手动建的任务等多久内启动的会话能认领它。
pub const CLAIM_WINDOW_MINUTES: i64 = 10;
/// 同一会话两次 fallback 摘要的最小间隔（docs/118 §6.1 的 60 秒防抖）。
pub const DIGEST_DEBOUNCE_SECONDS: i64 = 60;
/// 一轮结束后等会话记录落盘再补刷摘要的时间。
pub const DIGEST_SETTLE_MILLIS: u64 = 1500;
/// 防噪音：会话退出时总轮数低于它的自动任务直接归档（docs/118 §4）。
pub const NOISE_MIN_TURNS: i64 = 2;

/// 一个会话的启动上下文（来自 launch_history 与 TaskBinding）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionContext {
    pub cli_tool: String,
    pub project_path: String,
    pub workspace_name: Option<String>,
    pub resume_id: Option<String>,
    pub binding: Option<BindingContext>,
    /// 这次启动的 launch id（launch_history 每次启动一行，列名叫 project_id）
    pub launch_id: Option<String>,
}

/// 会话挂着的编排记录。
#[derive(Debug, Clone, PartialEq)]
pub struct BindingContext {
    pub id: String,
    pub title: String,
    pub is_worker: bool,
    /// leader 的 binding id（worker 才有）
    pub parent_binding_id: Option<String>,
    /// leader 的会话 id（worker 才有）
    pub parent_session_id: Option<String>,
    pub todo_id: Option<String>,
}

/// 服务对外部世界的全部依赖：查会话上下文、取终端实时状态。测试里换成假实现。
/// 会话已经发生过的对话（对账用：会话比工作台先跑起来，hook 没赶上）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionHistory {
    /// 第一句话（转录 → 会话索引 → 启动记录，按可信度取第一个有的）
    pub first_prompt: Option<String>,
    pub last_prompt: Option<String>,
    /// 已经提交过的用户轮数（读不到转录时为 0）
    pub user_turns: i64,
}

pub trait WorkbenchEnvironment: Send + Sync {
    /// 普通 shell 会话（不是 agent CLI）返回 `None`，不建任务。
    fn session_context(&self, session_id: &str) -> Option<SessionContext>;
    /// 此刻全部会话的终端状态。会话不在了就不在表里。
    fn live_statuses(&self) -> HashMap<String, LiveSessionStatus>;
    /// 会话在工作台接手之前已经说过什么。默认什么都不知道。
    fn session_history(&self, _session_id: &str, _context: &SessionContext) -> SessionHistory {
        SessionHistory::default()
    }
}

pub struct WorkbenchService {
    repo: WorkbenchRepository,
    env: Arc<dyn WorkbenchEnvironment>,
    emitter: RwLock<Arc<dyn EventEmitter>>,
    /// 串行化「查当前段 → 建任务 / 切段」，避免同一会话两条 hook 并发建出两张卡。
    write_lock: Mutex<()>,
    /// 会话 → 上次 fallback 摘要（时间, 输入指纹）。60 秒内输入没变才跳过。
    digest_at: Mutex<HashMap<String, (DateTime<Utc>, String)>>,
    /// 从卡上开的终端：launch id → (任务, 登记时间)。新会话按它精确归位。
    expected_launches: Mutex<HashMap<String, (String, DateTime<Utc>)>>,
}

fn now_string(now: DateTime<Utc>) -> String {
    now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn new_task_id() -> String {
    format!("wt-{}", uuid::Uuid::new_v4().simple())
}

fn new_link_id() -> String {
    format!("wl-{}", uuid::Uuid::new_v4().simple())
}

fn project_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
        .to_string()
}

fn same_project(a: &str, b: &str) -> bool {
    crate::utils::project_identity_key(a) == crate::utils::project_identity_key(b)
}

fn validate_title(title: &str) -> AppResult<String> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err(AppError::coded(
            "WORKBENCH_TITLE_REQUIRED",
            "task title is required",
        ));
    }
    Ok(digest::truncate_chars(trimmed, 200))
}

impl WorkbenchService {
    pub fn new(repo: WorkbenchRepository, env: Arc<dyn WorkbenchEnvironment>) -> Self {
        Self {
            repo,
            env,
            emitter: RwLock::new(Arc::new(NoopEmitter)),
            write_lock: Mutex::new(()),
            digest_at: Mutex::new(HashMap::new()),
            expected_launches: Mutex::new(HashMap::new()),
        }
    }

    pub fn set_emitter(&self, emitter: Arc<dyn EventEmitter>) {
        if let Ok(mut slot) = self.emitter.write() {
            *slot = emitter;
        }
    }

    fn emit_changed(&self, task_id: Option<&str>) {
        let emitter = match self.emitter.read() {
            Ok(slot) => slot.clone(),
            Err(_) => return,
        };
        let payload = serde_json::json!({ "taskId": task_id });
        if let Err(error) = emitter.emit(WORKBENCH_CHANGED_EVENT, payload) {
            tracing::debug!(%error, "[workbench] emit changed failed");
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.write_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn require_task(&self, id: &str) -> AppResult<WorkbenchTask> {
        self.repo
            .get_task(id)?
            .ok_or_else(|| AppError::NotFound(format!("workbench task not found: {id}")))
    }

    #[allow(clippy::too_many_arguments)]
    fn add_event(
        &self,
        task_id: &str,
        now: DateTime<Utc>,
        kind: &str,
        by: &str,
        text: &str,
        code: Option<&str>,
        session_id: Option<&str>,
    ) -> AppResult<()> {
        self.repo.add_event(&WorkbenchEvent {
            id: 0,
            task_id: task_id.to_string(),
            at: now_string(now),
            kind: kind.to_string(),
            text: text.to_string(),
            by: by.to_string(),
            code: code.map(str::to_string),
            session_id: session_id.map(str::to_string),
        })
    }

    // ============ 读 ============

    fn snapshot(&self) -> AppResult<Snapshot> {
        Ok(Snapshot {
            tasks: self.repo.list_tasks(true)?,
            sessions: self.repo.list_sessions()?,
            events: self.repo.list_events()?,
            digests: self.repo.list_digests()?,
            links: self.repo.list_links()?,
        })
    }

    /// 全部任务的脉络，状态按此刻的终端状态推导。
    pub fn list_threads(&self, query: &ListWorkbenchTasksQuery) -> AppResult<Vec<TaskThread>> {
        self.list_threads_at(query, Utc::now())
    }

    pub fn list_threads_at(
        &self,
        query: &ListWorkbenchTasksQuery,
        now: DateTime<Utc>,
    ) -> AppResult<Vec<TaskThread>> {
        let snapshot = self.snapshot()?;
        let live = self.env.live_statuses();
        let mut threads = thread::build_threads(&snapshot, &live, now);
        self.attach_schedules(&mut threads)?;
        Ok(threads
            .into_iter()
            .filter(|thread| query.include_archived || thread.state != WorkbenchState::Archived)
            .filter(|thread| {
                query
                    .workspace
                    .as_deref()
                    .is_none_or(|ws| thread.project.workspace.as_deref() == Some(ws))
            })
            .filter(|thread| {
                query
                    .states
                    .as_ref()
                    .is_none_or(|states| states.contains(&thread.state))
            })
            .collect())
    }

    pub fn get_thread(&self, id: &str) -> AppResult<Option<TaskThread>> {
        let query = ListWorkbenchTasksQuery {
            include_archived: true,
            ..Default::default()
        };
        Ok(self
            .list_threads(&query)?
            .into_iter()
            .find(|thread| thread.id == id))
    }

    /// 会话当前属于哪个任务。
    pub fn task_id_of_session(&self, session_id: &str) -> AppResult<Option<String>> {
        Ok(self
            .repo
            .current_segment(session_id)?
            .map(|segment| segment.task_id))
    }
}
