use crate::events::EventEmitter;
use crate::models::task_binding::*;
use crate::repository::TaskBindingRepository;
use crate::repository::{BindingTx, RowExpectation};
use crate::utils::error::{AppError, AppResult};
use std::collections::HashMap;
use std::sync::Arc;
use tracing::{debug, warn};

const TASK_BINDING_CHANGED_EVENT: &str = "task-binding-changed";
const TASK_BINDING_PATCH_MAX_BYTES: usize = 64 * 1024;
const TASK_BINDING_MERGE_PATCH_MAX_DEPTH: usize = 16;

#[cfg(test)]
#[path = "task_binding_leader_tests.rs"]
mod leader_tests;

#[cfg(test)]
#[path = "task_binding_rmw_tests.rs"]
mod rmw_tests;

#[cfg(test)]
#[path = "task_binding_xproc_tests.rs"]
mod xproc_tests;

#[cfg(test)]
#[path = "task_binding_race_tests.rs"]
mod race_tests;

#[path = "task_binding_publish.rs"]
mod publish;

/// TaskBinding 业务逻辑层
pub struct TaskBindingService {
    repo: Arc<TaskBindingRepository>,
    emitter: parking_lot::RwLock<Option<Arc<dyn EventEmitter>>>,
    /// 只保证本进程内事件 / 观察者按提交顺序发出（见 `task_binding_publish.rs`）。
    /// 读改写的正确性（旧值、只通知一次、report revision）由 SQL 事务保证，
    /// 跨进程同样成立（docs/123 S3），不依赖这把锁。
    publish_order: std::sync::Mutex<()>,
    /// 已提交、待发出的事件与观察者回调；回调执行时不持有任何服务锁。
    outbox: publish::Outbox,
    /// 子任务进入终态时的观察者（多阶段工作流驱动器用来唤醒，docs/114）。
    /// 覆盖所有写入路径（MCP / 终端退出 / UI）；回调只能做非阻塞的投递。
    terminal_observer: parking_lot::RwLock<Option<TerminalObserver>>,
    /// 子任务（有 parent）在进行中就退出、没上报结果时回调（docs/120 协同兜底）。
    unreported_exit_observers: parking_lot::RwLock<HashMap<&'static str, TerminalObserver>>,
    #[cfg(test)]
    test_hooks: publish::test_hooks::TestHooks,
}

/// Called after a child binding (one with a parent) is written in a terminal status.
pub type TerminalObserver = Arc<dyn Fn(&TaskBinding) + Send + Sync>;

impl TaskBindingService {
    pub fn writer(&self) -> &crate::repository::OrchestrationWriter {
        &self.repo.writer
    }

    pub fn new(repo: Arc<TaskBindingRepository>) -> Self {
        Self {
            repo,
            emitter: parking_lot::RwLock::new(None),
            publish_order: std::sync::Mutex::new(()),
            outbox: publish::Outbox::default(),
            terminal_observer: parking_lot::RwLock::new(None),
            unreported_exit_observers: parking_lot::RwLock::new(HashMap::new()),
            #[cfg(test)]
            test_hooks: Default::default(),
        }
    }

    /// 子任务进行中（pending/running/waiting）终端就消失时回调，绑定已被标为 failed。
    /// 已自行上报 completed/failed 的不会触发：leader 那时已经收到过 [worker-report]。
    /// 同一 `key` 再注册会替换旧回调（orchestrator 重启时不会叠加）。
    pub fn set_unreported_exit_observer(&self, key: &'static str, observer: TerminalObserver) {
        self.unreported_exit_observers.write().insert(key, observer);
    }

    pub fn set_terminal_observer(&self, observer: TerminalObserver) {
        *self.terminal_observer.write() = Some(observer);
    }

    fn notify_terminal_observer(&self, binding: &TaskBinding) {
        if binding.parent_id.is_none()
            || !matches!(
                binding.status,
                TaskBindingStatus::Completed | TaskBindingStatus::Failed
            )
        {
            return;
        }
        if let Some(observer) = self.terminal_observer.read().as_ref().cloned() {
            observer(binding);
        }
    }

    pub fn set_emitter(&self, emitter: Arc<dyn EventEmitter>) {
        *self.emitter.write() = Some(emitter);
    }

    /// 创建 TaskBinding
    pub fn create(&self, req: CreateTaskBindingRequest) -> AppResult<TaskBinding> {
        let binding = new_binding(req)?;
        self.write_and_publish(|tx, publications| {
            tx.insert(&binding)?;
            publications.changed(TaskBindingChangeOp::Create, &binding);
            Ok(())
        })?;
        Ok(binding)
    }

    pub(crate) fn completion_repository(&self) -> &TaskBindingRepository {
        &self.repo
    }

    /// 获取 TaskBinding
    pub fn get(&self, id: &str) -> AppResult<Option<TaskBinding>> {
        Ok(self.repo.get(id)?)
    }

    /// 按 metadata 回指找工作流任务的回执候选（docs/121 3.1b，最多 2 个；多于 1 个即有歧义）
    pub fn find_workflow_receipts(
        &self,
        pointer_key: &str,
        workflow_id: &str,
        stage_index: u32,
        task_key: &str,
        generation: i64,
    ) -> AppResult<Vec<TaskBinding>> {
        Ok(self.repo.find_workflow_receipts(
            pointer_key,
            workflow_id,
            stage_index,
            task_key,
            generation,
        )?)
    }

    /// 根据 session_id 查找
    pub fn find_by_session_id(&self, session_id: &str) -> AppResult<Option<TaskBinding>> {
        Ok(self.repo.find_by_session_id(session_id)?)
    }

    /// Persist the terminal lifecycle outcome for the TaskBinding that owns a session.
    ///
    /// A worker that has already reported a completed result with a non-empty
    /// summary keeps that result. Every other active or incomplete binding is
    /// failed when its terminal disappears, without fabricating progress.
    /// This runs in the backend so terminal state remains durable while the
    /// WebView is reloading or unavailable.
    pub fn record_terminal_exit(
        &self,
        session_id: &str,
        exit_code: i32,
    ) -> AppResult<Option<TaskBinding>> {
        let session_id = session_id.trim();
        if session_id.is_empty() {
            return Ok(None);
        }
        // Most exiting terminals own no binding: answer those from a plain read
        // instead of taking the database write lock.
        if self.repo.find_by_session_id(session_id)?.is_none() {
            return Ok(None);
        }

        // Lookup, decision and write share one transaction, so only the writer that
        // actually flips the binding to failed reports it (docs/123 S3).
        self.write_and_publish(|tx, publications| {
            let Some(existing) = tx.find_by_session_id(session_id)? else {
                return Ok(None);
            };

            let completed_by_worker = existing.status == TaskBindingStatus::Completed
                && existing
                    .completion_summary
                    .as_deref()
                    .is_some_and(|summary| !summary.trim().is_empty());
            let status = (!completed_by_worker && existing.status != TaskBindingStatus::Failed)
                .then_some(TaskBindingStatus::Failed);
            // `session-killed` has no process status and uses -1 as a sentinel.
            // It may arrive after the real `terminal-exit`; never let that
            // unknown value erase a code that was already observed.
            let should_update_exit_code = match existing.exit_code {
                Some(current) if exit_code == -1 && current != -1 => false,
                Some(current) => current != exit_code,
                None => true,
            };
            let exit_code = should_update_exit_code.then_some(exit_code);

            if status.is_none() && exit_code.is_none() {
                return Ok(Some(existing));
            }

            let flipped_to_failed = status.is_some();
            let was_in_progress = !matches!(
                existing.status,
                TaskBindingStatus::Completed | TaskBindingStatus::Failed
            );
            let request = prepare_update(UpdateTaskBindingRequest {
                status,
                exit_code,
                ..Default::default()
            })?;
            let binding = write_update(tx, &existing.id, &request, false)?;
            publications.updated(&binding, true);
            if was_in_progress && flipped_to_failed && binding.parent_id.is_some() {
                publications.unreported_exit(&binding);
            }
            Ok(Some(binding))
        })
    }

    /// 更新 TaskBinding
    pub fn update(&self, id: &str, req: UpdateTaskBindingRequest) -> AppResult<TaskBinding> {
        let req = prepare_update(req)?;
        self.write_and_publish(|tx, publications| {
            let binding = write_update(tx, id, &req, false)?;
            publications.updated(&binding, true);
            Ok(binding)
        })
    }

    /// 原子更新并返回更新前的 status。
    ///
    /// 用于 leader 终态通知去重：调用方若"先 get 旧状态、再 update"，两个并发
    /// 更新会都读到同一个非终态旧值、都判定为"跃迁到终态"而重复通知 leader。
    /// 这里在同一个 `BEGIN IMMEDIATE` 事务里读旧值并写新值，第二个调用（无论在
    /// 哪个进程）读到的旧状态已是第一个提交的新值（docs/123 S3）。
    pub fn update_returning_previous_status(
        &self,
        id: &str,
        req: UpdateTaskBindingRequest,
    ) -> AppResult<(Option<TaskBindingStatus>, TaskBinding)> {
        let req = prepare_update(req)?;
        self.write_and_publish(|tx, publications| {
            let old_status = tx.get(id)?.map(|binding| binding.status);
            let binding = write_update(tx, id, &req, false)?;
            publications.updated(&binding, true);
            Ok((old_status, binding))
        })
    }

    /// Keep report-version comparison atomic for concurrent completion updates,
    /// across processes: the previous revision and the returned row come from the
    /// same write transaction (docs/123 S3).
    pub fn update_returning_previous_report_revision(
        &self,
        id: &str,
        req: UpdateTaskBindingRequest,
    ) -> AppResult<(Option<i64>, TaskBinding)> {
        let req = prepare_update(req)?;
        self.write_and_publish(|tx, publications| {
            let previous = tx.get(id)?.map(|binding| binding.report_revision);
            let binding = write_update(tx, id, &req, false)?;
            publications.updated(&binding, true);
            Ok((previous, binding))
        })
    }

    /// JSON merge-patch style update. Only `metadata` is deeply merged; other
    /// fields follow UpdateTaskBindingRequest's existing "present means update"
    /// semantics.
    pub fn update_patch(&self, id: &str, patch: serde_json::Value) -> AppResult<TaskBinding> {
        self.write_and_publish(|tx, publications| {
            let existing = tx
                .get(id)?
                .ok_or_else(|| AppError::from(format!("TaskBinding '{}' not found", id)))?;
            let req = prepare_update(task_binding_patch_to_update_request(&existing, patch)?)?;
            let binding = write_update(tx, id, &req, false)?;
            publications.updated(&binding, true);
            Ok(binding)
        })
    }

    /// docs/123 S4 review round 2: in one `BEGIN IMMEDIATE` transaction, run
    /// `guard` (a conditional write on another table of the same database) and,
    /// only if it applied, merge-patch binding `id` with whatever `patch` returns
    /// for its current row. `false`: the guard did not apply, nothing was written.
    pub(crate) fn patch_if_guard(
        &self,
        id: &str,
        guard: impl FnOnce(&crate::repository::DbWrite<'_>) -> AppResult<bool>,
        patch: impl FnOnce(&TaskBinding) -> Option<serde_json::Value>,
    ) -> AppResult<bool> {
        self.write_and_publish(|tx, publications| {
            if !guard(tx.handle())? {
                return Ok(false);
            }
            let Some(existing) = tx.get(id)? else {
                return Ok(true);
            };
            if let Some(patch) = patch(&existing) {
                let req = prepare_update(task_binding_patch_to_update_request(&existing, patch)?)?;
                let binding = write_update(tx, id, &req, false)?;
                publications.updated(&binding, true);
            }
            Ok(true)
        })
    }

    /// Atomically append an item to a metadata array while preserving the
    /// binding's other metadata fields. Oldest items are trimmed first.
    pub fn append_metadata_array_item(
        &self,
        id: &str,
        key: &str,
        item: serde_json::Value,
        max_items: usize,
    ) -> AppResult<TaskBinding> {
        if key.trim().is_empty() {
            return Err(AppError::from(
                "TaskBinding metadata array key cannot be empty",
            ));
        }
        if max_items == 0 {
            return Err(AppError::from(
                "TaskBinding metadata array max_items must be greater than zero",
            ));
        }

        self.write_and_publish(|tx, publications| {
            let existing = tx
                .get(id)?
                .ok_or_else(|| AppError::from(format!("TaskBinding '{}' not found", id)))?;
            let metadata = append_metadata_item(existing.metadata, key, item, max_items);
            let req = prepare_update(UpdateTaskBindingRequest {
                metadata: Some(metadata),
                ..Default::default()
            })?;
            let binding = write_update(tx, id, &req, false)?;
            publications.updated(&binding, true);
            Ok(binding)
        })
    }

    /// 删除 TaskBinding
    pub fn delete(&self, id: &str) -> AppResult<bool> {
        self.write_and_publish(|tx, publications| {
            let deleted = tx.delete(id)?;
            if deleted {
                publications.deleted(id);
            }
            Ok(deleted)
        })
    }

    /// 原子级联删除 TaskBinding 及所有后代。
    pub fn delete_cascade(&self, id: &str) -> AppResult<bool> {
        // fix(H3) review: 级联删除在后端单事务内完成，避免前端多次删除的半失败状态。
        self.write_and_publish(|tx, publications| {
            let deleted_ids = tx.delete_cascade(id)?;
            for deleted_id in &deleted_ids {
                publications.deleted(deleted_id);
            }
            Ok(!deleted_ids.is_empty())
        })
    }

    /// 查询 TaskBindings
    pub fn query(&self, mut query: TaskBindingQuery) -> AppResult<TaskBindingQueryResult> {
        if query.normalized_plan_path.is_none() {
            query.normalized_plan_path = query.plan_path.as_deref().map(normalize_plan_path);
            if query.normalized_plan_path.is_some() {
                query.plan_path = None;
            }
        }
        Ok(self.repo.query(&query)?)
    }

    pub fn register_plan_leader(&self, req: RegisterPlanLeaderRequest) -> AppResult<TaskBinding> {
        let plan_path = req.plan_path.trim().to_string();
        if plan_path.is_empty() {
            return Err(AppError::from("planPath cannot be empty"));
        }
        let normalized_plan_path = normalize_plan_path(&plan_path);
        let project_path = req.project_path.trim().to_string();
        if project_path.is_empty() {
            return Err(AppError::from("projectPath cannot be empty"));
        }
        let session_id = clean_optional(req.session_id).ok_or_else(|| {
            AppError::from(
                "Plan leader requires sessionId; read CC_PANES_PTY_SESSION_ID from the current CC-Panes-launched session before calling register_plan_leader",
            )
        })?;

        // Lookup and rebinding share one transaction, so an old session's terminal
        // exit (in this or another process) cannot mark the replacement leader
        // failed between them, and two registrations cannot both create a leader.
        self.write_and_publish(|tx, publications| {
            let binding = if let Some(existing) =
                tx.find_leader_by_plan(&normalized_plan_path, Some(&project_path))?
            {
                let reset_result = matches!(
                    existing.status,
                    TaskBindingStatus::Completed | TaskBindingStatus::Failed
                ) || existing.session_id.as_deref() != Some(session_id.as_str());
                let request = prepare_update(UpdateTaskBindingRequest {
                    title: req.title,
                    role: Some(TaskBindingRole::Leader),
                    plan_path: Some(plan_path),
                    normalized_plan_path: Some(normalized_plan_path),
                    prompt: req.prompt,
                    session_id: Some(session_id),
                    resume_id: req.resume_id,
                    pane_id: req.pane_id,
                    tab_id: req.tab_id,
                    status: Some(TaskBindingStatus::Running),
                    metadata: req.metadata,
                    ..Default::default()
                })?;
                write_update(tx, &existing.id, &request, reset_result)?
            } else {
                let title = req
                    .title
                    .unwrap_or_else(|| format!("Plan: {}", plan_file_name(&plan_path)));
                let created = new_binding(CreateTaskBindingRequest {
                    title,
                    role: Some(TaskBindingRole::Leader),
                    parent_id: None,
                    plan_path: Some(plan_path),
                    normalized_plan_path: Some(normalized_plan_path),
                    prompt: req.prompt,
                    session_id: Some(session_id),
                    resume_id: req.resume_id,
                    pane_id: req.pane_id,
                    tab_id: req.tab_id,
                    todo_id: None,
                    project_path,
                    workspace_name: req.workspace_name,
                    cli_tool: req.cli_tool.or_else(|| Some("claude".to_string())),
                    worker_kind: None,
                    metadata: req.metadata,
                })?;
                tx.insert(&created)?;
                write_update(tx, &created.id, &running(), false)?
            };
            // fix(M1) review: register 的 create / update 静默，只发最终 Register 事件。
            publications.updated(&binding, false);
            publications.changed(TaskBindingChangeOp::Register, &binding);
            Ok(binding)
        })
    }

    /// The binding that owns `session_id`, or a new Running leader registered for it
    /// (docs/121 2.8b). A dispatch that names only `parentSessionId` uses this so the
    /// child gets a real `parent_id`: `report_to_leader`, `[worker-report]` pushes and
    /// `send_to_worker` then work as with `parentBindingId`. An existing binding is
    /// reused whatever its role (same lookup as `find_task_binding_by_session`); a new
    /// one is a plan-less leader shaped like `register_plan_leader`'s. Lookup and insert
    /// share one transaction, so concurrent children of one session adopt one leader.
    pub fn find_or_register_session_leader(
        &self,
        req: SessionLeaderRequest,
    ) -> AppResult<TaskBinding> {
        let session_id = clean_optional(Some(req.session_id))
            .ok_or_else(|| AppError::from("parentSessionId cannot be empty"))?;
        let project_path = req.project_path.trim().to_string();
        if project_path.is_empty() {
            return Err(AppError::from("projectPath cannot be empty"));
        }
        self.write_and_publish(|tx, publications| {
            if let Some(existing) = tx.find_by_session_id(&session_id)? {
                return Ok(existing);
            }
            let created = new_binding(CreateTaskBindingRequest {
                title: format!("Leader: {session_id}"),
                role: Some(TaskBindingRole::Leader),
                parent_id: None,
                plan_path: None,
                normalized_plan_path: None,
                prompt: None,
                session_id: Some(session_id.clone()),
                resume_id: None,
                pane_id: None,
                tab_id: None,
                todo_id: None,
                project_path,
                workspace_name: req.workspace_name,
                cli_tool: req.cli_tool,
                worker_kind: None,
                metadata: None,
            })?;
            tx.insert(&created)?;
            let binding = write_update(tx, &created.id, &running(), false)?;
            publications.updated(&binding, false);
            publications.changed(TaskBindingChangeOp::Register, &binding);
            Ok(binding)
        })
    }

    pub fn register_plan_worker(&self, req: RegisterPlanWorkerRequest) -> AppResult<TaskBinding> {
        let key = PlanCollaborationKey {
            leader_id: req.leader_id.clone(),
            plan_path: req.plan_path.clone(),
            normalized_plan_path: req.plan_path.as_deref().map(normalize_plan_path),
        };
        // Lookup and persist use the same normalized identity, so " pty-2 " finds
        // the binding stored as "pty-2" instead of creating a duplicate.
        let session_id = req.session_id.trim().to_string();
        let resume_id = clean_optional(req.resume_id);
        let cli_tool = clean_optional(req.cli_tool).unwrap_or_else(|| "codex".to_string());
        let title = req.title.unwrap_or_else(|| format!("Worker: {}", cli_tool));
        let worker_kind = normalize_worker_kind(req.worker_kind);

        // The leader is resolved inside the transaction: a concurrent delete_cascade
        // either removes the leader first (this fails) or also removes this worker.
        self.write_and_publish(|tx, publications| {
            let leader = resolve_leader(tx, &key)?;
            let plan_path = req
                .plan_path
                .or_else(|| leader.plan_path.clone())
                .ok_or_else(|| {
                    AppError::from("Plan worker requires planPath or a leader with planPath")
                })?;
            let normalized_plan_path = normalize_plan_path(&plan_path);

            let binding = if let Some(existing) =
                tx.find_worker_for_registration(&leader.id, &session_id, resume_id.as_deref())?
            {
                let request = prepare_update(UpdateTaskBindingRequest {
                    title: Some(title),
                    role: Some(TaskBindingRole::Worker),
                    parent_id: Some(leader.id),
                    plan_path: Some(plan_path),
                    normalized_plan_path: Some(normalized_plan_path),
                    prompt: req.prompt,
                    session_id: Some(session_id),
                    resume_id,
                    pane_id: req.pane_id,
                    tab_id: req.tab_id,
                    status: Some(TaskBindingStatus::Running),
                    worker_kind,
                    metadata: req.metadata,
                    ..Default::default()
                })?;
                write_update(tx, &existing.id, &request, false)?
            } else {
                let created = new_binding(CreateTaskBindingRequest {
                    title,
                    role: Some(TaskBindingRole::Worker),
                    parent_id: Some(leader.id),
                    plan_path: Some(plan_path),
                    normalized_plan_path: Some(normalized_plan_path),
                    prompt: req.prompt,
                    session_id: Some(session_id),
                    resume_id,
                    pane_id: req.pane_id,
                    tab_id: req.tab_id,
                    todo_id: None,
                    project_path: req.project_path,
                    workspace_name: req.workspace_name,
                    cli_tool: Some(cli_tool),
                    worker_kind,
                    metadata: req.metadata,
                })?;
                tx.insert(&created)?;
                write_update(tx, &created.id, &running(), false)?
            };
            // fix(M1) review: worker register 的 create / update 静默，只发最终 Register 事件。
            publications.updated(&binding, false);
            publications.changed(TaskBindingChangeOp::Register, &binding);
            Ok(binding)
        })
    }

    /// Backward-compatible wrapper for callers still using the old child name.
    pub fn register_plan_child(&self, req: RegisterPlanChildRequest) -> AppResult<TaskBinding> {
        self.register_plan_worker(req)
    }

    pub fn get_plan_collaboration(
        &self,
        key: PlanCollaborationKey,
        verbose: bool,
    ) -> AppResult<PlanCollaboration> {
        let leader = resolve_leader(self.repo.as_ref(), &key)?;
        let workers = self.repo.find_workers_of(&leader.id)?;
        Ok(collaboration_from_bindings(
            leader,
            workers,
            &HashMap::new(),
            verbose,
        ))
    }

    pub fn reconcile_plan_collaboration(
        &self,
        key: PlanCollaborationKey,
        live_sessions: Vec<PlanLiveSession>,
        verbose: bool,
    ) -> AppResult<PlanCollaboration> {
        let live_map = live_sessions
            .into_iter()
            .map(|session| (session.session_id.clone(), session))
            .collect::<HashMap<_, _>>();

        let leader = resolve_leader(self.repo.as_ref(), &key)?;
        let workers = self.repo.find_workers_of(&leader.id)?;
        let changes = reconcile_changes(&leader, &workers, &live_map);

        let (refreshed_leader, refreshed_workers) = if changes.is_empty() {
            let refreshed = self
                .repo
                .get(&leader.id)?
                .ok_or_else(|| AppError::from("Plan leader disappeared during reconcile"))?;
            let workers = self.repo.find_workers_of(&refreshed.id)?;
            (refreshed, workers)
        } else {
            self.write_and_publish(|tx, publications| {
                let mut reconciled = false;
                for (observed, request) in &changes {
                    // Only while the row is still the attempt read above: a worker
                    // re-registered meanwhile (new session, new revision) or a
                    // result stored by another writer is left alone (docs/123 S3).
                    let expected = RowExpectation {
                        session_id: observed.session_id.as_deref(),
                        report_revision: observed.report_revision,
                        status: request.status.as_ref().map(|_| &observed.status),
                    };
                    reconciled |= tx.update_if_unchanged(&observed.id, &expected, request)?;
                }
                let refreshed = tx
                    .get(&leader.id)?
                    .ok_or_else(|| AppError::from("Plan leader disappeared during reconcile"))?;
                let workers = tx.find_workers_of(&refreshed.id)?;
                if reconciled {
                    // fix(M1) review: reconcile 批量更新后只发一次 Reconcile 事件，避免事件风暴。
                    publications.changed(TaskBindingChangeOp::Reconcile, &refreshed);
                }
                Ok((refreshed, workers))
            })?
        };
        Ok(collaboration_from_bindings(
            refreshed_leader,
            refreshed_workers,
            &live_map,
            verbose,
        ))
    }

    fn emit_changed(&self, op: TaskBindingChangeOp, id: &str, binding: Option<&TaskBinding>) {
        let Some(emitter) = self.emitter.read().as_ref().cloned() else {
            return;
        };
        let mut payload = serde_json::json!({
            "op": op.as_str(),
            "id": id,
        });
        if let Some(binding) = binding {
            payload["binding"] = serde_json::to_value(binding).unwrap_or(serde_json::Value::Null);
        }
        let _ = emitter.emit(TASK_BINDING_CHANGED_EVENT, payload);
    }
}

/// Reads a plan leader resolution needs; implemented outside and inside a write tx.
trait LeaderLookup {
    fn binding(&self, id: &str) -> AppResult<Option<TaskBinding>>;
    fn leader_by_plan(&self, normalized_plan_path: &str) -> AppResult<Option<TaskBinding>>;
}

impl LeaderLookup for TaskBindingRepository {
    fn binding(&self, id: &str) -> AppResult<Option<TaskBinding>> {
        Ok(self.get(id)?)
    }

    fn leader_by_plan(&self, normalized_plan_path: &str) -> AppResult<Option<TaskBinding>> {
        Ok(self.find_leader_by_plan(normalized_plan_path, None)?)
    }
}

impl LeaderLookup for BindingTx<'_> {
    fn binding(&self, id: &str) -> AppResult<Option<TaskBinding>> {
        self.get(id)
    }

    fn leader_by_plan(&self, normalized_plan_path: &str) -> AppResult<Option<TaskBinding>> {
        self.find_leader_by_plan(normalized_plan_path, None)
    }
}

fn resolve_leader(
    lookup: &impl LeaderLookup,
    key: &PlanCollaborationKey,
) -> AppResult<TaskBinding> {
    if let Some(leader_id) = key.leader_id.as_deref().filter(|id| !id.trim().is_empty()) {
        let binding = lookup
            .binding(leader_id)?
            .ok_or_else(|| AppError::from(format!("Plan leader '{}' not found", leader_id)))?;
        if binding.role != TaskBindingRole::Leader {
            return Err(AppError::from(format!(
                "TaskBinding '{}' is not a plan leader",
                leader_id
            )));
        }
        return Ok(binding);
    }

    let normalized_plan_path = key
        .normalized_plan_path
        .clone()
        .or_else(|| key.plan_path.as_deref().map(normalize_plan_path))
        .ok_or_else(|| AppError::from("leaderId or planPath is required"))?;

    lookup
        .leader_by_plan(&normalized_plan_path)?
        .ok_or_else(|| {
            AppError::from(format!(
                "Plan leader for '{}' not found",
                key.plan_path.as_deref().unwrap_or(&normalized_plan_path)
            ))
        })
}

/// What reconcile would change, decided from one read of the leader and workers:
/// live sessions get their current pane/tab, dead running workers become waiting.
fn reconcile_changes<'a>(
    leader: &'a TaskBinding,
    workers: &'a [TaskBinding],
    live_map: &HashMap<String, PlanLiveSession>,
) -> Vec<(&'a TaskBinding, UpdateTaskBindingRequest)> {
    let mut changes = Vec::new();
    for binding in std::iter::once(leader).chain(workers.iter()) {
        let Some(session_id) = binding.session_id.as_deref() else {
            continue;
        };
        if let Some(live) = live_map.get(session_id) {
            if live.pane_id != binding.pane_id || live.tab_id != binding.tab_id {
                let request = UpdateTaskBindingRequest {
                    pane_id: live.pane_id.clone(),
                    tab_id: live.tab_id.clone(),
                    ..Default::default()
                };
                // A pane/tab of None writes nothing (no SET clause), as before.
                if request.pane_id.is_some() || request.tab_id.is_some() {
                    changes.push((binding, request));
                }
            }
            continue;
        }
        if binding.role == TaskBindingRole::Worker && binding.status == TaskBindingStatus::Running {
            changes.push((
                binding,
                UpdateTaskBindingRequest {
                    status: Some(TaskBindingStatus::Waiting),
                    ..Default::default()
                },
            ));
        }
    }
    changes
}

#[derive(Debug, Clone, Copy)]
enum TaskBindingChangeOp {
    Create,
    Update,
    Delete,
    Register,
    Reconcile,
}

impl TaskBindingChangeOp {
    fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Delete => "delete",
            Self::Register => "register",
            Self::Reconcile => "reconcile",
        }
    }
}

fn collaboration_from_bindings(
    leader: TaskBinding,
    workers: Vec<TaskBinding>,
    live_map: &HashMap<String, PlanLiveSession>,
    verbose: bool,
) -> PlanCollaboration {
    let leader = entry_from_binding(leader, live_map, verbose);
    let workers = workers
        .into_iter()
        .map(|binding| entry_from_binding(binding, live_map, verbose))
        .collect::<Vec<_>>();
    PlanCollaboration {
        total: workers.len() as u32,
        leader,
        workers,
    }
}

fn entry_from_binding(
    binding: TaskBinding,
    live_map: &HashMap<String, PlanLiveSession>,
    verbose: bool,
) -> PlanCollaborationEntry {
    let live = binding
        .session_id
        .as_deref()
        .and_then(|session_id| live_map.get(session_id));
    let is_live = live.is_some();
    let can_relaunch =
        binding.resume_id.is_some() || binding.plan_path.is_some() || binding.prompt.is_some();
    PlanCollaborationEntry {
        id: binding.id,
        title: binding.title,
        role: binding.role,
        parent_id: binding.parent_id,
        plan_path: binding.plan_path,
        normalized_plan_path: binding.normalized_plan_path,
        project_path: binding.project_path,
        workspace_name: binding.workspace_name,
        cli_tool: binding.cli_tool,
        status: binding.status,
        progress: binding.progress,
        worker_kind: binding.worker_kind,
        session_id: binding.session_id,
        resume_id: binding.resume_id,
        pane_id: binding.pane_id,
        tab_id: binding.tab_id,
        is_live,
        can_relaunch,
        live_pane_id: live.and_then(|session| session.pane_id.clone()),
        live_tab_id: live.and_then(|session| session.tab_id.clone()),
        prompt: verbose.then_some(binding.prompt).flatten(),
        completion_summary: verbose.then_some(binding.completion_summary).flatten(),
        metadata: verbose.then_some(binding.metadata).flatten(),
        created_at: binding.created_at,
        updated_at: binding.updated_at,
    }
}

fn running() -> UpdateTaskBindingRequest {
    UpdateTaskBindingRequest {
        status: Some(TaskBindingStatus::Running),
        ..Default::default()
    }
}

/// Validate an update request and fill derived fields; pure, no DB access.
fn prepare_update(mut req: UpdateTaskBindingRequest) -> AppResult<UpdateTaskBindingRequest> {
    debug!("svc::update_task_binding");
    if let Some(ref title) = req.title {
        if title.trim().is_empty() {
            return Err(AppError::from("TaskBinding title cannot be empty"));
        }
    }

    // 验证 progress 范围
    if let Some(progress) = req.progress {
        if !(0..=100).contains(&progress) {
            return Err(AppError::from("Progress must be between 0 and 100"));
        }
    }

    if req.normalized_plan_path.is_none() {
        req.normalized_plan_path = req.plan_path.as_deref().map(normalize_plan_path);
    }
    Ok(req)
}

/// Write a prepared update and read the row back inside the same transaction, so
/// the returned binding is exactly what this writer committed.
fn write_update(
    tx: &BindingTx<'_>,
    id: &str,
    req: &UpdateTaskBindingRequest,
    reset_result: bool,
) -> AppResult<TaskBinding> {
    tx.update_with_result_reset(id, req, reset_result)?;
    tx.get(id)?
        .ok_or_else(|| AppError::from(format!("TaskBinding '{}' not found", id)))
}

fn append_metadata_item(
    metadata: Option<serde_json::Value>,
    key: &str,
    item: serde_json::Value,
    max_items: usize,
) -> serde_json::Value {
    let mut metadata =
        metadata.unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
    if !metadata.is_object() {
        metadata = serde_json::Value::Object(serde_json::Map::new());
    }
    let items = metadata
        .as_object_mut()
        .expect("metadata was normalized to an object")
        .entry(key.to_string())
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    if !items.is_array() {
        *items = serde_json::Value::Array(Vec::new());
    }
    let items = items
        .as_array_mut()
        .expect("metadata field was normalized to an array");
    items.push(item);
    if items.len() > max_items {
        items.drain(..items.len() - max_items);
    }
    metadata
}

/// Validate a create request and build the new Pending row (not yet persisted).
fn new_binding(req: CreateTaskBindingRequest) -> AppResult<TaskBinding> {
    debug!("svc::create_task_binding");
    let title = req.title.trim().to_string();
    if title.is_empty() {
        return Err(AppError::from("TaskBinding title cannot be empty"));
    }

    let plan_path = clean_optional(req.plan_path);
    let normalized_plan_path = clean_optional(req.normalized_plan_path)
        .or_else(|| plan_path.as_deref().map(normalize_plan_path));

    let now = chrono::Utc::now().to_rfc3339();
    Ok(TaskBinding {
        id: uuid::Uuid::new_v4().to_string(),
        title,
        role: req.role.unwrap_or(TaskBindingRole::Task),
        parent_id: clean_optional(req.parent_id),
        plan_path,
        normalized_plan_path,
        prompt: req.prompt,
        session_id: clean_optional(req.session_id),
        resume_id: clean_optional(req.resume_id),
        pane_id: clean_optional(req.pane_id),
        tab_id: clean_optional(req.tab_id),
        todo_id: clean_optional(req.todo_id),
        project_path: req.project_path,
        workspace_name: clean_optional(req.workspace_name),
        cli_tool: clean_optional(req.cli_tool).unwrap_or_else(|| "claude".to_string()),
        status: TaskBindingStatus::Pending,
        report_revision: 0,
        progress: 0,
        completion_summary: None,
        exit_code: None,
        sort_order: 0,
        worker_kind: clean_optional(req.worker_kind),
        metadata: req.metadata,
        created_at: now.clone(),
        updated_at: now,
    })
}

fn clean_optional(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// worker_kind 值域校验：只接受 "reviewer"，其它非空值按 None 处理并记 warn（协议宽容，不 hard fail）。
fn normalize_worker_kind(value: Option<String>) -> Option<String> {
    let value = clean_optional(value)?;
    if value == "reviewer" {
        Some(value)
    } else {
        warn!(worker_kind = %value, "Unknown workerKind value, treating as unset");
        None
    }
}

fn task_binding_patch_to_update_request(
    existing: &TaskBinding,
    patch: serde_json::Value,
) -> AppResult<UpdateTaskBindingRequest> {
    let patch_len = serde_json::to_vec(&patch)
        .map_err(|error| AppError::from(format!("Invalid TaskBinding patch: {}", error)))?
        .len();
    if patch_len > TASK_BINDING_PATCH_MAX_BYTES {
        return Err(AppError::from(format!(
            "TaskBinding patch must be <= {} bytes",
            TASK_BINDING_PATCH_MAX_BYTES
        )));
    }

    let patch_object = patch
        .as_object()
        .ok_or_else(|| AppError::from("TaskBinding patch must be a JSON object"))?;

    let mut request_object = serde_json::Map::new();
    // fix(C1) review: patch 字段白名单，只允许 UI 安全字段，关键绑定字段静默丢弃并记录 warn。
    for (key, value) in patch_object {
        match key.as_str() {
            "title" | "status" | "progress" | "completionSummary" | "exitCode" | "sortOrder"
            | "metadata" | "prompt" => {
                request_object.insert(key.clone(), value.clone());
            }
            "role" | "parentId" | "planPath" | "normalizedPlanPath" | "resumeId" | "sessionId"
            | "paneId" | "tabId" | "workerKind" => {
                warn!(field = %key, "Dropping protected TaskBinding patch field");
            }
            _ => {
                warn!(field = %key, "Dropping unsupported TaskBinding patch field");
            }
        }
    }
    let metadata_patch = request_object.remove("metadata");
    let mut request: UpdateTaskBindingRequest =
        serde_json::from_value(serde_json::Value::Object(request_object))
            .map_err(|error| AppError::from(format!("Invalid TaskBinding patch: {}", error)))?;

    if let Some(metadata_patch) = metadata_patch {
        let mut metadata = existing
            .metadata
            .clone()
            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
        // fix(H1) review: merge-patch 递归深度限制，防止极深 JSON 占用栈/CPU。
        apply_json_merge_patch(&mut metadata, metadata_patch, 0)?;
        request.metadata = Some(metadata);
    }

    Ok(request)
}

fn apply_json_merge_patch(
    target: &mut serde_json::Value,
    patch: serde_json::Value,
    depth: usize,
) -> AppResult<()> {
    if depth > TASK_BINDING_MERGE_PATCH_MAX_DEPTH {
        return Err(AppError::from(format!(
            "TaskBinding metadata patch depth must be <= {}",
            TASK_BINDING_MERGE_PATCH_MAX_DEPTH
        )));
    }

    match patch {
        serde_json::Value::Object(patch_object) => {
            if !target.is_object() {
                *target = serde_json::Value::Object(serde_json::Map::new());
            }
            let Some(target_object) = target.as_object_mut() else {
                return Ok(());
            };
            for (key, value) in patch_object {
                if value.is_null() {
                    target_object.remove(&key);
                } else {
                    apply_json_merge_patch(
                        target_object.entry(key).or_insert(serde_json::Value::Null),
                        value,
                        depth + 1,
                    )?;
                }
            }
        }
        other => {
            *target = other;
        }
    }
    Ok(())
}

/// Plan 路径的协作比较键。输出形式是持久化契约（`normalized_plan_path` 列），保持不变：
/// Windows 盘符（含 `/mnt/<x>/...` 与指向挂载盘的 WSL UNC）统一为小写 `x:/...`，
/// 其余路径只统一分隔符、去重复与尾部 `/`，**不**改大小写。
pub fn normalize_plan_path(path: &str) -> String {
    let trimmed = path.trim();
    // 只认 UNC 本身指向的挂载盘；路径中部出现的 `/mnt/` 不是挂载点。
    if let Some((_, posix)) = cc_panes_paths::parse_wsl_unc(trimmed) {
        if let Some(drive_form) = mounted_drive_plan_path(&collapse_slashes(posix)) {
            return drive_form;
        }
    }

    let without_verbatim = trimmed
        .strip_prefix(r"\\?\")
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
        .unwrap_or(trimmed);
    let normalized = collapse_slashes(without_verbatim.replace('\\', "/"))
        .trim_end_matches('/')
        .to_string();

    if let Some(drive_form) = mounted_drive_plan_path(&normalized) {
        return drive_form;
    }

    let bytes = normalized.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        normalized.to_ascii_lowercase()
    } else {
        normalized
    }
}

fn collapse_slashes(mut value: String) -> String {
    while value.contains("//") {
        value = value.replace("//", "/");
    }
    value
}

/// `/mnt/<x>/rest` → `x:/rest`（小写）；`/mnt/<x>` 本身与非挂载路径返回 `None`。
fn mounted_drive_plan_path(posix: &str) -> Option<String> {
    let drive = cc_panes_paths::mnt_drive_letter(posix)?;
    let rest = posix.get("/mnt/x/".len()..)?.trim_matches('/');
    if rest.is_empty() {
        return None;
    }
    Some(format!("{drive}:/{rest}").to_ascii_lowercase())
}

fn plan_file_name(path: &str) -> String {
    path.replace('\\', "/")
        .rsplit('/')
        .next()
        .filter(|value| !value.is_empty())
        .unwrap_or("plan.md")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::{Database, TaskBindingRepository};

    fn service() -> TaskBindingService {
        let db = Arc::new(Database::new_in_memory().expect("should create db"));
        TaskBindingService::new(Arc::new(TaskBindingRepository::new(db)))
    }

    fn session_binding(
        service: &TaskBindingService,
        session_id: &str,
        status: TaskBindingStatus,
        completion_summary: Option<&str>,
        exit_code: Option<i32>,
    ) -> TaskBinding {
        let created = service
            .create(CreateTaskBindingRequest {
                title: "Session task".into(),
                role: Some(TaskBindingRole::Task),
                parent_id: None,
                plan_path: None,
                normalized_plan_path: None,
                prompt: Some("implement".into()),
                session_id: Some(session_id.into()),
                resume_id: None,
                pane_id: None,
                tab_id: None,
                todo_id: None,
                project_path: "D:/repo".into(),
                workspace_name: None,
                cli_tool: Some("codex".into()),
                worker_kind: None,
                metadata: None,
            })
            .expect("create binding");
        service
            .update(
                &created.id,
                UpdateTaskBindingRequest {
                    status: Some(status),
                    completion_summary: completion_summary.map(str::to_string),
                    exit_code,
                    ..Default::default()
                },
            )
            .expect("set binding state")
    }

    #[test]
    fn record_terminal_exit_fails_an_unreported_task_without_changing_progress() {
        let service = service();
        let binding = session_binding(
            &service,
            "session-running",
            TaskBindingStatus::Running,
            None,
            None,
        );

        let updated = service
            .record_terminal_exit("session-running", 23)
            .expect("record exit")
            .expect("binding should exist");

        assert_eq!(updated.id, binding.id);
        assert_eq!(updated.status, TaskBindingStatus::Failed);
        assert_eq!(updated.exit_code, Some(23));
        assert_eq!(updated.progress, 0);
        assert_eq!(updated.completion_summary, None);
    }

    #[test]
    fn unreported_exit_observer_fires_only_for_in_progress_children() {
        let service = service();
        let seen = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
        let sink = seen.clone();
        service.set_unreported_exit_observer(
            "test",
            Arc::new(move |binding: &TaskBinding| {
                sink.lock().push(binding.id.clone());
            }),
        );
        let parent = session_binding(&service, "leader", TaskBindingStatus::Running, None, None);
        let child = |sid: &str, status, summary: Option<&str>| {
            let binding = session_binding(&service, sid, status, summary, None);
            service
                .update(
                    &binding.id,
                    UpdateTaskBindingRequest {
                        parent_id: Some(parent.id.clone()),
                        ..Default::default()
                    },
                )
                .expect("set parent")
        };
        let running = child("w-running", TaskBindingStatus::Running, None);
        let reported = child("w-failed", TaskBindingStatus::Failed, Some("boom"));
        let done = child("w-done", TaskBindingStatus::Completed, Some("ok"));

        for sid in ["w-running", "w-failed", "w-done", "leader"] {
            service.record_terminal_exit(sid, 1).expect("record exit");
        }
        // Second exit event for the same worker must not notify again.
        service
            .record_terminal_exit("w-running", -1)
            .expect("record exit");

        assert_eq!(*seen.lock(), vec![running.id]);
        let _ = (reported, done);
    }

    #[test]
    fn record_terminal_exit_preserves_a_reported_completion() {
        let service = service();
        let binding = session_binding(
            &service,
            "session-completed",
            TaskBindingStatus::Completed,
            Some("implementation and tests complete"),
            None,
        );

        let updated = service
            .record_terminal_exit("session-completed", 0)
            .expect("record exit")
            .expect("binding should exist");

        assert_eq!(updated.id, binding.id);
        assert_eq!(updated.status, TaskBindingStatus::Completed);
        assert_eq!(
            updated.completion_summary.as_deref(),
            Some("implementation and tests complete")
        );
        assert_eq!(updated.exit_code, Some(0));
    }

    #[test]
    fn record_terminal_exit_rejects_an_unreported_completed_state() {
        let service = service();
        session_binding(
            &service,
            "session-empty-completion",
            TaskBindingStatus::Completed,
            Some("   "),
            None,
        );

        let updated = service
            .record_terminal_exit("session-empty-completion", 0)
            .expect("record exit")
            .expect("binding should exist");

        assert_eq!(updated.status, TaskBindingStatus::Failed);
        assert_eq!(updated.exit_code, Some(0));
    }

    #[test]
    fn record_terminal_exit_ignores_unknown_or_blank_sessions() {
        let service = service();

        assert!(service
            .record_terminal_exit("missing-session", -1)
            .expect("unknown session is valid")
            .is_none());
        assert!(service
            .record_terminal_exit("   ", -1)
            .expect("blank session is valid")
            .is_none());
    }

    #[test]
    fn record_terminal_exit_does_not_replace_known_code_with_unknown_sentinel() {
        {
            let service = service();
            session_binding(
                &service,
                "session-exit-order",
                TaskBindingStatus::Running,
                None,
                None,
            );

            let first = service
                .record_terminal_exit("session-exit-order", 7)
                .expect("record real exit")
                .expect("binding should exist");
            assert_eq!(first.exit_code, Some(7));

            let second = service
                .record_terminal_exit("session-exit-order", -1)
                .expect("record late kill")
                .expect("binding should exist");
            assert_eq!(second.status, TaskBindingStatus::Failed);
            assert_eq!(second.exit_code, Some(7));
        }

        let service2 = service();
        session_binding(
            &service2,
            "session-kill-first",
            TaskBindingStatus::Running,
            None,
            None,
        );
        assert_eq!(
            service2
                .record_terminal_exit("session-kill-first", -1)
                .expect("record kill")
                .expect("binding should exist")
                .exit_code,
            Some(-1)
        );
        assert_eq!(
            service2
                .record_terminal_exit("session-kill-first", 9)
                .expect("record real exit")
                .expect("binding should exist")
                .exit_code,
            Some(9)
        );
    }

    #[test]
    fn test_normalize_plan_path_unifies_windows_and_wsl_drive_paths() {
        assert_eq!(
            normalize_plan_path(r"D:\repo\.claude\plans\Plan.md"),
            "d:/repo/.claude/plans/plan.md"
        );
        assert_eq!(
            normalize_plan_path("/mnt/d/repo/.claude/plans/Plan.md"),
            "d:/repo/.claude/plans/plan.md"
        );
        assert_eq!(
            normalize_plan_path(r"\\wsl.localhost\Ubuntu\mnt\d\repo\.claude\plans\Plan.md"),
            "d:/repo/.claude/plans/plan.md"
        );
        assert_eq!(
            normalize_plan_path(r"\\wsl$\Ubuntu\mnt\D\repo\.claude\plans\Plan.md"),
            "d:/repo/.claude/plans/plan.md"
        );
        assert_eq!(
            normalize_plan_path(r"\\?\D:\repo\.claude\plans\Plan.md"),
            "d:/repo/.claude/plans/plan.md"
        );
    }

    #[test]
    fn test_normalize_plan_path_ignores_mid_path_mnt_decoy() {
        // 旧实现在任意位置 find("/mnt/")，会把 /home/u/mnt/a/foo 误转成 a:/foo。
        assert_eq!(
            normalize_plan_path("/home/u/mnt/a/foo/plan.md"),
            "/home/u/mnt/a/foo/plan.md"
        );
        assert_eq!(
            normalize_plan_path(r"D:\work\mnt\c\plan.md"),
            "d:/work/mnt/c/plan.md"
        );
        assert_eq!(
            normalize_plan_path(r"\\wsl.localhost\Ubuntu\home\u\mnt\a\Plan.md"),
            "/wsl.localhost/Ubuntu/home/u/mnt/a/Plan.md"
        );
    }

    #[test]
    fn test_normalize_plan_path_keeps_wsl_linux_case() {
        assert_eq!(
            normalize_plan_path("/home/User/repo/.claude/plans/Plan.md/"),
            "/home/User/repo/.claude/plans/Plan.md"
        );
        // 非挂载盘的 WSL UNC 保持历史输出形式（只合并斜杠），不改大小写。
        assert_eq!(
            normalize_plan_path(r"\\wsl.localhost\Ubuntu\home\User\Plan.md"),
            "/wsl.localhost/Ubuntu/home/User/Plan.md"
        );
        assert_eq!(normalize_plan_path("/mnt/d"), "/mnt/d");
    }

    #[test]
    fn test_register_leader_is_idempotent_by_plan_and_project() {
        let service = service();
        let first = service
            .register_plan_leader(RegisterPlanLeaderRequest {
                plan_path: r"D:\repo\.claude\plans\plan.md".into(),
                project_path: "D:/repo".into(),
                title: Some("First".into()),
                prompt: None,
                session_id: Some("pty-1".into()),
                resume_id: None,
                pane_id: None,
                tab_id: None,
                workspace_name: None,
                cli_tool: None,
                metadata: None,
            })
            .expect("register first");
        let second = service
            .register_plan_leader(RegisterPlanLeaderRequest {
                plan_path: "/mnt/d/repo/.claude/plans/plan.md".into(),
                project_path: "D:/repo".into(),
                title: Some("Second".into()),
                prompt: None,
                session_id: Some("pty-2".into()),
                resume_id: Some("resume-2".into()),
                pane_id: None,
                tab_id: None,
                workspace_name: None,
                cli_tool: None,
                metadata: None,
            })
            .expect("register second");

        assert_eq!(first.id, second.id);
        assert_eq!(second.title, "Second");
        assert_eq!(second.session_id.as_deref(), Some("pty-2"));
        assert_eq!(second.resume_id.as_deref(), Some("resume-2"));
    }

    #[test]
    fn test_register_leader_requires_session_id() {
        let service = service();
        let error = service
            .register_plan_leader(RegisterPlanLeaderRequest {
                plan_path: r"D:\repo\.claude\plans\plan.md".into(),
                project_path: "D:/repo".into(),
                title: Some("Leader".into()),
                prompt: None,
                session_id: Some("   ".into()),
                resume_id: None,
                pane_id: None,
                tab_id: None,
                workspace_name: None,
                cli_tool: None,
                metadata: None,
            })
            .expect_err("leader registration without sessionId should fail");

        assert!(error.to_string().contains("requires sessionId"));
    }

    #[test]
    fn test_register_worker_requires_existing_leader() {
        let service = service();
        let result = service.register_plan_worker(RegisterPlanWorkerRequest {
            leader_id: Some("missing".into()),
            plan_path: None,
            session_id: "pty-worker".into(),
            project_path: "D:/repo".into(),
            title: None,
            prompt: None,
            resume_id: None,
            pane_id: None,
            tab_id: None,
            workspace_name: None,
            cli_tool: None,
            worker_kind: None,
            metadata: None,
        });

        assert!(result.is_err());
    }

    #[test]
    fn update_patch_deep_merges_metadata_without_dropping_siblings() {
        let service = service();
        let binding = service
            .create(CreateTaskBindingRequest {
                title: "Worker".into(),
                role: Some(TaskBindingRole::Worker),
                parent_id: None,
                plan_path: None,
                normalized_plan_path: None,
                prompt: None,
                session_id: None,
                resume_id: None,
                pane_id: None,
                tab_id: None,
                todo_id: None,
                project_path: "D:/repo".into(),
                workspace_name: None,
                cli_tool: Some("codex".into()),
                worker_kind: None,
                metadata: Some(serde_json::json!({
                    "monitorMode": "worker_report",
                    "ui": {
                        "muted": false,
                        "retryOf": "old"
                    }
                })),
            })
            .expect("create");

        let updated = service
            .update_patch(
                &binding.id,
                serde_json::json!({
                    "metadata": {
                        "ui": {
                            "muted": true,
                            "retryOf": null
                        }
                    }
                }),
            )
            .expect("patch");

        let metadata = updated.metadata.expect("metadata");
        assert_eq!(metadata["monitorMode"], "worker_report");
        assert_eq!(metadata["ui"]["muted"], true);
        assert!(metadata["ui"].get("retryOf").is_none());
    }

    #[test]
    fn update_patch_ignores_protected_binding_fields() {
        let service = service();
        let binding = service
            .create(CreateTaskBindingRequest {
                title: "Worker".into(),
                role: Some(TaskBindingRole::Worker),
                parent_id: Some("leader-1".into()),
                plan_path: Some("D:/repo/.claude/plans/plan.md".into()),
                normalized_plan_path: Some("d:/repo/.claude/plans/plan.md".into()),
                prompt: Some("old prompt".into()),
                session_id: Some("pty-old".into()),
                resume_id: Some("resume-old".into()),
                pane_id: Some("pane-old".into()),
                tab_id: Some("tab-old".into()),
                todo_id: None,
                project_path: "D:/repo".into(),
                workspace_name: None,
                cli_tool: Some("codex".into()),
                worker_kind: None,
                metadata: Some(serde_json::json!({ "ui": { "muted": false } })),
            })
            .expect("create");

        let updated = service
            .update_patch(
                &binding.id,
                serde_json::json!({
                    "title": "Allowed title",
                    "prompt": "allowed prompt",
                    "status": "running",
                    "progress": 42,
                    "role": "leader",
                    "parentId": "leader-2",
                    "planPath": "D:/other/plan.md",
                    "normalizedPlanPath": "d:/other/plan.md",
                    "resumeId": "resume-new",
                    "sessionId": "pty-new",
                    "paneId": "pane-new",
                    "tabId": "tab-new",
                    "metadata": { "ui": { "muted": true } }
                }),
            )
            .expect("patch");

        // fix(C1) review: 允许字段生效，role/parent/session/pane/tab/plan 等关键字段被忽略。
        assert_eq!(updated.title, "Allowed title");
        assert_eq!(updated.prompt.as_deref(), Some("allowed prompt"));
        assert_eq!(updated.status, TaskBindingStatus::Running);
        assert_eq!(updated.progress, 42);
        assert_eq!(updated.role, TaskBindingRole::Worker);
        assert_eq!(updated.parent_id.as_deref(), Some("leader-1"));
        assert_eq!(
            updated.plan_path.as_deref(),
            Some("D:/repo/.claude/plans/plan.md")
        );
        assert_eq!(
            updated.normalized_plan_path.as_deref(),
            Some("d:/repo/.claude/plans/plan.md")
        );
        assert_eq!(updated.session_id.as_deref(), Some("pty-old"));
        assert_eq!(updated.resume_id.as_deref(), Some("resume-old"));
        assert_eq!(updated.pane_id.as_deref(), Some("pane-old"));
        assert_eq!(updated.tab_id.as_deref(), Some("tab-old"));
        assert_eq!(updated.metadata.unwrap()["ui"]["muted"], true);
    }

    #[test]
    fn append_metadata_array_item_preserves_fields_and_trims_oldest() {
        let service = service();
        let binding = service
            .create(CreateTaskBindingRequest {
                title: "Leader".into(),
                role: Some(TaskBindingRole::Leader),
                parent_id: None,
                plan_path: None,
                normalized_plan_path: None,
                prompt: None,
                session_id: Some("leader-session".into()),
                resume_id: None,
                pane_id: None,
                tab_id: None,
                todo_id: None,
                project_path: "D:/repo".into(),
                workspace_name: None,
                cli_tool: Some("claude".into()),
                worker_kind: None,
                metadata: Some(serde_json::json!({ "kept": true })),
            })
            .expect("create");

        for index in 0..3 {
            service
                .append_metadata_array_item(
                    &binding.id,
                    "events",
                    serde_json::json!({ "index": index }),
                    2,
                )
                .expect("append event");
        }

        let updated = service.get(&binding.id).unwrap().unwrap();
        let metadata = updated.metadata.expect("metadata");
        assert_eq!(metadata["kept"], true);
        assert_eq!(metadata["events"].as_array().unwrap().len(), 2);
        assert_eq!(metadata["events"][0]["index"], 1);
        assert_eq!(metadata["events"][1]["index"], 2);
    }

    #[test]
    fn test_reconcile_marks_dead_running_worker_waiting_without_clearing_pane() {
        let service = service();
        let leader = service
            .register_plan_leader(RegisterPlanLeaderRequest {
                plan_path: "D:/repo/.claude/plans/plan.md".into(),
                project_path: "D:/repo".into(),
                title: None,
                prompt: None,
                session_id: Some("pty-leader".into()),
                resume_id: None,
                pane_id: Some("pane-leader".into()),
                tab_id: None,
                workspace_name: None,
                cli_tool: None,
                metadata: None,
            })
            .expect("leader");
        let worker = service
            .register_plan_worker(RegisterPlanWorkerRequest {
                leader_id: Some(leader.id.clone()),
                plan_path: None,
                session_id: "pty-worker".into(),
                project_path: "D:/repo".into(),
                title: None,
                prompt: None,
                resume_id: None,
                pane_id: Some("pane-worker".into()),
                tab_id: Some("tab-worker".into()),
                workspace_name: None,
                cli_tool: None,
                worker_kind: None,
                metadata: None,
            })
            .expect("worker");

        let result = service
            .reconcile_plan_collaboration(
                PlanCollaborationKey {
                    leader_id: Some(leader.id),
                    plan_path: None,
                    normalized_plan_path: None,
                },
                Vec::new(),
                false,
            )
            .expect("reconcile");

        let reconciled_worker = result
            .workers
            .iter()
            .find(|item| item.id == worker.id)
            .expect("worker result");
        assert_eq!(reconciled_worker.status, TaskBindingStatus::Waiting);
        assert_eq!(reconciled_worker.pane_id.as_deref(), Some("pane-worker"));
        assert!(!reconciled_worker.is_live);
    }

    fn register_test_leader(service: &TaskBindingService) -> TaskBinding {
        service
            .register_plan_leader(RegisterPlanLeaderRequest {
                plan_path: "D:/repo/.claude/plans/plan.md".into(),
                project_path: "D:/repo".into(),
                title: None,
                prompt: None,
                session_id: Some("pty-leader".into()),
                resume_id: None,
                pane_id: None,
                tab_id: None,
                workspace_name: None,
                cli_tool: None,
                metadata: None,
            })
            .expect("leader")
    }

    fn worker_request(
        leader_id: &str,
        session_id: &str,
        worker_kind: Option<&str>,
    ) -> RegisterPlanWorkerRequest {
        RegisterPlanWorkerRequest {
            leader_id: Some(leader_id.to_string()),
            plan_path: None,
            session_id: session_id.to_string(),
            project_path: "D:/repo".into(),
            title: None,
            prompt: None,
            resume_id: None,
            pane_id: None,
            tab_id: None,
            workspace_name: None,
            cli_tool: None,
            worker_kind: worker_kind.map(str::to_string),
            metadata: None,
        }
    }

    #[test]
    fn test_register_worker_kind_reviewer_visible_without_verbose() {
        let service = service();
        let leader = register_test_leader(&service);
        let worker = service
            .register_plan_worker(worker_request(&leader.id, "pty-reviewer", Some("reviewer")))
            .expect("register reviewer");
        assert_eq!(worker.worker_kind.as_deref(), Some("reviewer"));

        let collaboration = service
            .get_plan_collaboration(
                PlanCollaborationKey {
                    leader_id: Some(leader.id),
                    plan_path: None,
                    normalized_plan_path: None,
                },
                false,
            )
            .expect("collaboration");
        let entry = collaboration
            .workers
            .iter()
            .find(|item| item.id == worker.id)
            .expect("worker entry");
        // 常驻投影：verbose=false 也能看到 workerKind。
        assert_eq!(entry.worker_kind.as_deref(), Some("reviewer"));
    }

    #[test]
    fn test_register_worker_kind_defaults_to_none() {
        let service = service();
        let leader = register_test_leader(&service);
        let worker = service
            .register_plan_worker(worker_request(&leader.id, "pty-plain", None))
            .expect("register worker");
        assert_eq!(worker.worker_kind, None);
    }

    #[test]
    fn test_register_worker_kind_unknown_value_falls_back_to_none() {
        let service = service();
        let leader = register_test_leader(&service);
        let worker = service
            .register_plan_worker(worker_request(&leader.id, "pty-odd", Some("auditor")))
            .expect("register worker");
        assert_eq!(worker.worker_kind, None);
    }
}
