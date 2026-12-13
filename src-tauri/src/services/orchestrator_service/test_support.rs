//! orchestrator_service 测试共享夹具：多个测试模块（主测试模块、`include!` 的测试文件、
//! 各子模块的 `mod tests`）共用的假后端、运行时构造器和数据构造器。

use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub(super) fn wait_test_status(session_id: &str, status: SessionStatus) -> SessionStatusInfo {
    SessionStatusInfo {
        session_id: session_id.to_string(),
        status,
        last_output_at: 0,
        pid: Some(1),
        exit_code: None,
        current_tool_name: None,
        current_tool_use_id: None,
        current_tool_summary: None,
        updated_at: 0,
        osc_progress: None,
        resource_policy: None,
        job_memory_warning: None,
        runtime_kind: None,
        wsl_distro: None,
        heavy_queue: None,
    }
}

#[derive(Default)]
pub(super) struct LaunchPromptTestBackend {
    pub(super) creates: Mutex<Vec<CoreCreateSessionRequest>>,
    pub(super) submits: Mutex<Vec<(String, String)>>,
    pub(super) kills: Mutex<Vec<String>>,
    pub(super) ready: AtomicBool,
    pub(super) sequence: AtomicUsize,
    /// 后端是否具备凭证能力（老 daemon 为 false，此时创建路径不写凭证）
    pub(super) claims: AtomicBool,
    /// 模拟 claim-capable daemon 漏发凭证：persist 必须 fail-closed 并清掉会话
    pub(super) omit_provenance: AtomicBool,
}

impl TerminalBackend for LaunchPromptTestBackend {
    fn create_session(
        &self,
        request: CoreCreateSessionRequest,
    ) -> cc_panes_core::utils::AppResult<String> {
        self.creates
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(request);
        let sequence = self.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(format!("launch-session-{sequence}"))
    }

    fn write(&self, _session_id: &str, _data: &str) -> cc_panes_core::utils::AppResult<()> {
        Ok(())
    }

    fn submit_text_to_session(
        &self,
        session_id: &str,
        text: &str,
    ) -> cc_panes_core::utils::AppResult<()> {
        self.submits
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push((session_id.to_string(), text.to_string()));
        Ok(())
    }

    fn is_paste_ready(&self, _session_id: &str) -> cc_panes_core::utils::AppResult<bool> {
        Ok(self.ready.load(Ordering::SeqCst))
    }

    fn resize(
        &self,
        _session_id: &str,
        _cols: u16,
        _rows: u16,
    ) -> cc_panes_core::utils::AppResult<()> {
        Ok(())
    }

    fn kill(&self, session_id: &str) -> cc_panes_core::utils::AppResult<()> {
        self.kills
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(session_id.to_string());
        Ok(())
    }

    fn get_all_status(&self) -> cc_panes_core::utils::AppResult<Vec<SessionStatusInfo>> {
        Ok(Vec::new())
    }

    fn get_session_status(
        &self,
        _session_id: &str,
    ) -> cc_panes_core::utils::AppResult<Option<SessionStatusInfo>> {
        Ok(None)
    }

    fn get_session_output(
        &self,
        session_id: &str,
        _lines: usize,
    ) -> cc_panes_core::utils::AppResult<cc_panes_core::services::terminal_service::SessionOutput>
    {
        Ok(cc_panes_core::services::terminal_service::SessionOutput {
            session_id: session_id.to_string(),
            lines: Vec::new(),
            exited: None,
            retained: None,
        })
    }

    fn get_session_replay_snapshot(
        &self,
        _session_id: &str,
    ) -> cc_panes_core::utils::AppResult<Option<cc_panes_core::models::TerminalReplaySnapshot>>
    {
        Ok(None)
    }

    fn claims_supported(&self) -> bool {
        self.claims.load(Ordering::SeqCst)
    }

    fn session_provenance(
        &self,
        session_id: &str,
    ) -> cc_panes_core::utils::AppResult<Option<cc_panes_core::models::TerminalSessionProvenance>>
    {
        if self.omit_provenance.load(Ordering::SeqCst) {
            return Ok(None);
        }
        Ok(Some(cc_panes_core::models::TerminalSessionProvenance {
            session_id: session_id.to_string(),
            daemon_generation: 11,
            birth_nonce: format!("nonce-{session_id}"),
            origin_instance_id: Some("inst-orch".to_string()),
            origin_layout_id: Some("layout-1".to_string()),
            origin_tab_id: Some("tab-1".to_string()),
            origin_terminal_pane_id: Some("leaf-1".to_string()),
            project_path: "/tmp/project".to_string(),
            runtime_kind: "local".to_string(),
            cli_tool: "claude".to_string(),
            resume_id: None,
            created_at_ms: 1_234,
        }))
    }
}

/// `Database::new_in_memory` 是 core 内部的 `#[cfg(test)]`，下游 crate 用不了；
/// 跟 terminal_commands 的持久化测试一样走 `new_fallback`（内存库）。
pub(super) fn make_session_restore_service() -> (Arc<SessionRestoreService>, tempfile::TempDir) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let app_paths = Arc::new(AppPaths::new(Some(
        tmp.path().to_string_lossy().to_string(),
    )));
    let db = Arc::new(cc_panes_core::repository::Database::new_fallback().expect("fallback db"));
    (Arc::new(SessionRestoreService::new(db, app_paths)), tmp)
}

/// launch 超时回收的观察点：三种回收动作各记一条，测试按到达顺序核对。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReclaimEvent {
    CancelLaunch(String),
    KillWithReason(String, KillReason),
    Release(String),
}

/// 慢后端：create 阻塞在闸门上直到测试放行，之后才交出 session id。
/// 超时分支的回收动作（cancel_launch + 后台按 reused_existing 分流）
/// 全部记进 channel，供测试断言。
struct SlowLaunchTestBackend {
    /// 测试放行前 create 一直阻塞——保证 deadline 必然先于创建完成触发。
    gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    reused_existing: bool,
    events: tokio::sync::mpsc::UnboundedSender<ReclaimEvent>,
}

impl TerminalBackend for SlowLaunchTestBackend {
    fn create_session(
        &self,
        _request: CoreCreateSessionRequest,
    ) -> cc_panes_core::utils::AppResult<String> {
        if let Some(gate) = self
            .gate
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            let _ = gate.recv();
        }
        Ok("slow-session-1".to_string())
    }

    fn create_session_with_outcome(
        &self,
        request: CoreCreateSessionRequest,
    ) -> cc_panes_core::utils::AppResult<cc_panes_core::services::CreateSessionOutcome> {
        let session_id = self.create_session(request)?;
        Ok(cc_panes_core::services::CreateSessionOutcome {
            session_id,
            reused_existing: self.reused_existing,
            resolved_model_id: None,
            resolved_account_id: None,
            resolved_provider_id: None,
        })
    }

    fn write(&self, _session_id: &str, _data: &str) -> cc_panes_core::utils::AppResult<()> {
        Ok(())
    }

    fn submit_text_to_session(
        &self,
        _session_id: &str,
        _text: &str,
    ) -> cc_panes_core::utils::AppResult<()> {
        Ok(())
    }

    fn resize(
        &self,
        _session_id: &str,
        _cols: u16,
        _rows: u16,
    ) -> cc_panes_core::utils::AppResult<()> {
        Ok(())
    }

    fn kill(&self, session_id: &str) -> cc_panes_core::utils::AppResult<()> {
        let _ = self.events.send(ReclaimEvent::KillWithReason(
            session_id.to_string(),
            KillReason::Unknown,
        ));
        Ok(())
    }

    fn kill_with_reason(
        &self,
        session_id: &str,
        reason: KillReason,
    ) -> cc_panes_core::utils::AppResult<()> {
        let _ = self
            .events
            .send(ReclaimEvent::KillWithReason(session_id.to_string(), reason));
        Ok(())
    }

    fn cancel_launch(&self, launch_id: &str) -> cc_panes_core::utils::AppResult<()> {
        let _ = self
            .events
            .send(ReclaimEvent::CancelLaunch(launch_id.to_string()));
        Ok(())
    }

    fn release_session(&self, session_id: &str) -> cc_panes_core::utils::AppResult<()> {
        let _ = self
            .events
            .send(ReclaimEvent::Release(session_id.to_string()));
        Ok(())
    }

    fn get_all_status(&self) -> cc_panes_core::utils::AppResult<Vec<SessionStatusInfo>> {
        Ok(Vec::new())
    }

    fn get_session_status(
        &self,
        _session_id: &str,
    ) -> cc_panes_core::utils::AppResult<Option<SessionStatusInfo>> {
        Ok(None)
    }

    fn get_session_output(
        &self,
        session_id: &str,
        _lines: usize,
    ) -> cc_panes_core::utils::AppResult<cc_panes_core::services::terminal_service::SessionOutput>
    {
        Ok(cc_panes_core::services::terminal_service::SessionOutput {
            session_id: session_id.to_string(),
            lines: Vec::new(),
            exited: None,
            retained: None,
        })
    }

    fn get_session_replay_snapshot(
        &self,
        _session_id: &str,
    ) -> cc_panes_core::utils::AppResult<Option<cc_panes_core::models::TerminalReplaySnapshot>>
    {
        Ok(None)
    }
}

/// 跑一次必然超时的创建，回收动作按到达顺序收集。
///
/// `CREATE_LAUNCH_DEADLINE` 是 50s 常量（不可注入），所以走虚拟时钟：
/// `start_paused` 下由 `advance` 显式跨过 deadline。后端阻塞在闸门上，
/// 直到超时分支已返回后才放行——「超时先于创建完成」的现场因此确定复现，
/// 不依赖任何 sleep 竞速。
pub(super) async fn run_launch_timeout(reused_existing: bool) -> (String, Vec<ReclaimEvent>) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (gate_tx, gate_rx) = std::sync::mpsc::channel();
    let backend = Arc::new(SlowLaunchTestBackend {
        gate: Mutex::new(Some(gate_rx)),
        reused_existing,
        events: tx,
    });
    let state = Arc::new(TerminalBackendState::new(backend));

    let mut launch = tokio::spawn(create_backend_session_with_deadline(
        state,
        None,
        None,
        launch_prompt_test_request(),
    ));

    // 让 spawn_blocking 真的开始跑（并卡在闸门上），再跨过 deadline。
    tokio::task::yield_now().await;
    tokio::time::advance(CREATE_LAUNCH_DEADLINE + std::time::Duration::from_secs(1)).await;

    // Ok 分支带 `Arc<dyn TerminalBackend>`（无 Debug），不能用 expect_err。
    let error = match (&mut launch).await.expect("launch task joins") {
        Err(error) => error,
        Ok((session_id, ..)) => {
            panic!("slow backend must trip the launch deadline, got {session_id}")
        }
    };

    // 超时已返回给调用方，现在才让创建落地——回收必须由后台任务补做。
    drop(gate_tx);

    let mut events = Vec::new();
    while events.len() < 2 {
        match rx.recv().await {
            Some(event) => events.push(event),
            None => break,
        }
    }
    (error, events)
}

pub(super) fn launch_prompt_test_request() -> CoreCreateSessionRequest {
    CoreCreateSessionRequest {
        launch_id: Some("launch-id".to_string()),
        project_path: "/tmp/project".to_string(),
        launch_cwd: None,
        cols: 120,
        rows: 30,
        workspace_name: None,
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        provider_selection: LaunchProviderSelection::default(),
        launch_profile_id: None,
        workspace_path: None,
        workspace_snapshot_id: None,
        origin_layout_id: None,
        origin_tab_id: None,
        origin_terminal_pane_id: None,
        expected_saved_session_id: None,
        launch_claude: true,
        cli_tool: CliTool::Claude,
        resume_id: None,
        skip_mcp: false,
        append_system_prompt: None,
        initial_prompt: None,
        yolo_mode: None,
        adapter_options: None,
        extra_env: None,
        ssh: None,
        wsl: None,
    }
}

#[derive(Default)]
pub(super) struct DirectiveTestBackend {
    pub(super) submit_error: Mutex<Option<String>>,
    pub(super) before_submit: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    pub(super) after_submit_status: Mutex<Option<SessionStatus>>,
    pub(super) statuses: Mutex<HashMap<String, SessionStatus>>,
    pub(super) writes: Mutex<Vec<(String, String)>>,
    pub(super) submits: Mutex<Vec<(String, String)>>,
    pub(super) provenance: Mutex<HashMap<String, cc_panes_core::models::TerminalSessionProvenance>>,
}

impl DirectiveTestBackend {
    pub(super) fn set_provenance(
        &self,
        provenance: cc_panes_core::models::TerminalSessionProvenance,
    ) {
        self.provenance
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(provenance.session_id.clone(), provenance);
    }

    pub(super) fn set_status(&self, session_id: &str, status: SessionStatus) {
        self.statuses
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(session_id.to_string(), status);
    }

    pub(super) fn writes(&self) -> Vec<(String, String)> {
        self.writes
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    pub(super) fn submits(&self) -> Vec<(String, String)> {
        self.submits
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

impl TerminalBackend for DirectiveTestBackend {
    fn create_session(
        &self,
        _request: CoreCreateSessionRequest,
    ) -> cc_panes_core::utils::AppResult<String> {
        Ok("directive-session".to_string())
    }

    fn write(&self, session_id: &str, data: &str) -> cc_panes_core::utils::AppResult<()> {
        self.writes
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push((session_id.to_string(), data.to_string()));
        Ok(())
    }

    fn submit_text_to_session(
        &self,
        session_id: &str,
        text: &str,
    ) -> cc_panes_core::utils::AppResult<()> {
        if let Some(hook) = self.before_submit.lock().unwrap().take() {
            hook();
        }
        if let Some(error) = self.submit_error.lock().unwrap().take() {
            return Err(cc_panes_core::utils::AppError::from(error));
        }
        self.submits
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push((session_id.to_string(), text.to_string()));
        if let Some(status) = self.after_submit_status.lock().unwrap().take() {
            self.set_status(session_id, status);
        }
        Ok(())
    }

    fn resize(
        &self,
        _session_id: &str,
        _cols: u16,
        _rows: u16,
    ) -> cc_panes_core::utils::AppResult<()> {
        Ok(())
    }

    fn kill(&self, _session_id: &str) -> cc_panes_core::utils::AppResult<()> {
        Ok(())
    }

    fn get_all_status(&self) -> cc_panes_core::utils::AppResult<Vec<SessionStatusInfo>> {
        Ok(self
            .statuses
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .map(|(session_id, status)| wait_test_status(session_id, *status))
            .collect())
    }

    fn get_session_status(
        &self,
        session_id: &str,
    ) -> cc_panes_core::utils::AppResult<Option<SessionStatusInfo>> {
        Ok(self
            .statuses
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(session_id)
            .copied()
            .map(|status| wait_test_status(session_id, status)))
    }

    fn get_session_output(
        &self,
        session_id: &str,
        _lines: usize,
    ) -> cc_panes_core::utils::AppResult<cc_panes_core::services::terminal_service::SessionOutput>
    {
        Ok(cc_panes_core::services::terminal_service::SessionOutput {
            session_id: session_id.to_string(),
            lines: Vec::new(),
            exited: None,
            retained: None,
        })
    }

    fn get_session_replay_snapshot(
        &self,
        _session_id: &str,
    ) -> cc_panes_core::utils::AppResult<Option<cc_panes_core::models::TerminalReplaySnapshot>>
    {
        Ok(None)
    }

    fn adoption_snapshot(
        &self,
    ) -> cc_panes_core::utils::AppResult<cc_panes_core::services::TerminalAdoptionSnapshot> {
        Ok(cc_panes_core::services::TerminalAdoptionSnapshot {
            claims_supported: false,
            daemon_generation: None,
            owner_instance_id: None,
            captured_at_ms: 0,
            complete: true,
            sessions: self.get_all_status()?,
            claims: HashMap::new(),
            provenance: self
                .provenance
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone(),
        })
    }
}

pub(super) fn directive_test_service() -> Arc<crate::services::TaskBindingService> {
    let db =
        Arc::new(cc_panes_core::repository::Database::new_fallback().expect("fallback database"));
    Arc::new(crate::services::TaskBindingService::new(Arc::new(
        cc_panes_core::repository::TaskBindingRepository::new(db),
    )))
}

pub(super) fn register_directive_plan(
    service: &crate::services::TaskBindingService,
    worker_sessions: &[&str],
) -> (TaskBinding, Vec<TaskBinding>) {
    use crate::models::task_binding::{RegisterPlanLeaderRequest, RegisterPlanWorkerRequest};

    let leader = service
        .register_plan_leader(RegisterPlanLeaderRequest {
            plan_path: "D:/repo/.claude/plans/directive.md".to_string(),
            project_path: "D:/repo".to_string(),
            title: Some("Directive leader".to_string()),
            prompt: None,
            session_id: Some("leader-session".to_string()),
            resume_id: None,
            pane_id: None,
            tab_id: None,
            workspace_name: None,
            cli_tool: None,
            metadata: Some(serde_json::json!({ "kept": true })),
        })
        .expect("register leader");
    let workers = worker_sessions
        .iter()
        .map(|session_id| {
            service
                .register_plan_worker(RegisterPlanWorkerRequest {
                    leader_id: Some(leader.id.clone()),
                    plan_path: None,
                    session_id: (*session_id).to_string(),
                    project_path: "D:/repo".to_string(),
                    title: None,
                    prompt: None,
                    resume_id: None,
                    pane_id: None,
                    tab_id: None,
                    workspace_name: None,
                    cli_tool: None,
                    worker_kind: None,
                    metadata: None,
                })
                .expect("register worker")
        })
        .collect();
    (leader, workers)
}

#[derive(Clone, Default)]
pub(super) struct RecordingPipeEmitter {
    pub(super) events: Arc<Mutex<Vec<serde_json::Value>>>,
}

impl cc_panes_core::events::EventEmitter for RecordingPipeEmitter {
    fn emit(&self, _event: &str, payload: serde_json::Value) -> anyhow::Result<()> {
        self.events
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(payload);
        Ok(())
    }
}

pub(super) fn directive_test_runtime_with_events(
    backend: Arc<DirectiveTestBackend>,
    service: Arc<crate::services::TaskBindingService>,
) -> (DirectiveRuntime, Arc<Mutex<Vec<serde_json::Value>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let emitter = RecordingPipeEmitter {
        events: events.clone(),
    };
    let runtime = DirectiveRuntime {
        terminal_backend: Arc::new(TerminalBackendState::new(backend)),
        session_state_machine: Arc::new(cc_panes_core::services::SessionStateMachine::new()),
        task_binding_service: service,
        pending_directives: Arc::new(Mutex::new(PendingDirectiveMap::new())),
        directive_delivery_locks: Arc::new(Mutex::new(HashMap::new())),
        pipe_event_service: Arc::new(PipeEventService::new(Arc::new(emitter))),
    };
    (runtime, events)
}

pub(super) fn directive_test_runtime(
    backend: Arc<DirectiveTestBackend>,
    service: Arc<crate::services::TaskBindingService>,
) -> DirectiveRuntime {
    directive_test_runtime_with_events(backend, service).0
}

pub(super) fn test_pending_directive(
    leader_id: &str,
    worker_id: &str,
    session_id: &str,
    message_key: &str,
    queued_at: std::time::Instant,
) -> PendingDirective {
    PendingDirective {
        id: uuid::Uuid::new_v4().to_string(),
        kind: DirectiveKind::LeaderDirective,
        leader_binding_id: leader_id.to_string(),
        worker_binding_id: worker_id.to_string(),
        worker_session_id: session_id.to_string(),
        workspace_id: "workspace-test".to_string(),
        message: format!("message-{message_key}"),
        submit: true,
        attempt: 0,
        queued_at,
        tab_route: None,
    }
}

pub(super) fn orchestrator_project_profile_workspace_service(
) -> (tempfile::TempDir, WorkspaceService) {
    let dir = tempfile::tempdir().expect("create workspace test directory");
    let service = WorkspaceService::new(dir.path().join("workspaces"));
    service
        .create_workspace("alpha", None)
        .expect("create alpha workspace");
    service
        .add_project("alpha", r"D:\Repos\App")
        .expect("register project");
    (dir, service)
}

pub(super) fn test_pending_report_worker(id: &str) -> TaskBinding {
    TaskBinding {
        id: id.to_string(),
        title: format!("worker-{id}"),
        role: crate::models::task_binding::TaskBindingRole::Worker,
        parent_id: Some("leader-1".to_string()),
        plan_path: None,
        normalized_plan_path: None,
        prompt: None,
        session_id: Some(format!("session-{id}")),
        resume_id: None,
        pane_id: None,
        tab_id: None,
        todo_id: None,
        project_path: "D:/repo".to_string(),
        workspace_name: None,
        cli_tool: "codex".to_string(),
        status: TaskBindingStatus::Completed,
        report_revision: 0,
        progress: 100,
        completion_summary: Some(format!("summary-{id}")),
        exit_code: None,
        sort_order: 0,
        worker_kind: None,
        metadata: None,
        created_at: "2026-07-04T00:00:00Z".to_string(),
        updated_at: "2026-07-04T00:00:00Z".to_string(),
    }
}

pub(super) fn local_runtime() -> ResolvedLaunchRuntime {
    ResolvedLaunchRuntime {
        kind: LaunchRuntimeKind::Local,
        source: "test",
        notice: None,
        wsl: None,
        ssh: None,
    }
}

// ============ 阶段 2 端口假实现（docs/121 §3.3） ============

/// [`RecordingUi`] 记下的一次 emit。
#[derive(Debug, Clone)]
pub(super) struct RecordedEmit {
    /// `emit_to` 的窗口标签；广播为 `None`。
    pub(super) target: Option<String>,
    pub(super) event: String,
    /// 与 Tauri 发给前端的 JSON 文本逐字节相同。
    pub(super) payload_json: String,
    /// emit 发生那一刻 pending 表里的 request_id（排序后），用来断言「先登记再发」。
    pub(super) pending_at_emit: Vec<String>,
}

impl RecordedEmit {
    pub(super) fn payload(&self) -> serde_json::Value {
        serde_json::from_str(&self.payload_json).expect("payload is json")
    }
}

/// 记录型 [`ports::OrchestratorUi`]：记下每次 emit；可配置发送失败、
/// 在 emit 内同步应答全部 pending（模拟前端在 emit 返回前就回包）、或丢弃发送端。
#[derive(Default)]
pub(super) struct RecordingUi {
    pending: ports::PendingQueryMap,
    emitted: Mutex<Vec<RecordedEmit>>,
    fail_with: Mutex<Option<String>>,
    reply: Mutex<Option<String>>,
    drop_pending: AtomicBool,
    pub(super) ccchan_says: Mutex<Vec<(String, u64)>>,
}

impl RecordingUi {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// 之后的 emit 都返回 `Err(message)`（仍会被记录）。
    pub(super) fn fail_emits(&self, message: &str) {
        *self.fail_with.lock().unwrap() = Some(message.to_string());
    }

    /// 之后每次 emit 都用 `data` 应答当时全部 pending 查询。
    pub(super) fn reply_with(&self, data: &str) {
        *self.reply.lock().unwrap() = Some(data.to_string());
    }

    /// 之后每次 emit 都把 pending 表里的发送端直接丢掉（不应答）。
    pub(super) fn drop_pending_on_emit(&self) {
        self.drop_pending.store(true, Ordering::SeqCst);
    }

    pub(super) fn emitted(&self) -> Vec<RecordedEmit> {
        self.emitted.lock().unwrap().clone()
    }

    pub(super) fn pending_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.pending.lock().unwrap().keys().cloned().collect();
        ids.sort();
        ids
    }

    fn record(
        &self,
        target: Option<&str>,
        event: &str,
        payload_json: String,
    ) -> std::result::Result<(), String> {
        let pending_at_emit = self.pending_ids();
        self.emitted.lock().unwrap().push(RecordedEmit {
            target: target.map(str::to_string),
            event: event.to_string(),
            payload_json,
            pending_at_emit: pending_at_emit.clone(),
        });
        if let Some(message) = self.fail_with.lock().unwrap().clone() {
            return Err(message);
        }
        if self.drop_pending.load(Ordering::SeqCst) {
            self.pending.lock().unwrap().clear();
        }
        if let Some(data) = self.reply.lock().unwrap().clone() {
            for id in pending_at_emit {
                ports::deliver_frontend_reply(&self.pending, &id, data.clone());
            }
        }
        Ok(())
    }
}

impl ports::OrchestratorUi for RecordingUi {
    fn emit_json(&self, event: &str, payload_json: String) -> std::result::Result<(), String> {
        self.record(None, event, payload_json)
    }

    fn emit_json_to(
        &self,
        target: &str,
        event: &str,
        payload_json: String,
    ) -> std::result::Result<(), String> {
        self.record(Some(target), event, payload_json)
    }

    fn pending_queries(&self) -> &ports::PendingQueryMap {
        &self.pending
    }

    fn ccchan_say(&self, text: String, duration_ms: u64) -> std::result::Result<(), String> {
        self.ccchan_says.lock().unwrap().push((text, duration_ms));
        if let Some(message) = self.fail_with.lock().unwrap().clone() {
            return Err(message);
        }
        Ok(())
    }
}

/// [`RecordingNotifier`] 记下的一次调用。
#[derive(Debug, Clone, PartialEq)]
pub(super) enum NotifierCall {
    Trigger {
        kind: String,
        source: Option<String>,
    },
    TurnEnd {
        session_id: String,
        turn_seq: u64,
    },
    WaitingInput(String),
    Error {
        session_id: String,
        error_type: Option<String>,
    },
    SessionExited {
        session_id: String,
        exit_code: i32,
    },
    SlowTool {
        session_id: String,
        tool_name: String,
        tool_use_id: Option<String>,
        seconds: u64,
    },
}

/// 记录型 [`ports::OrchestratorNotifier`]；`trigger` 默认返回 sent，可配置成错误。
#[derive(Default)]
pub(super) struct RecordingNotifier {
    pub(super) calls: Mutex<Vec<NotifierCall>>,
    pub(super) trigger_error: Mutex<Option<String>>,
}

impl ports::OrchestratorNotifier for RecordingNotifier {
    fn trigger(
        &self,
        request: NotificationRequest,
    ) -> std::result::Result<crate::services::NotificationTriggerResult, String> {
        self.calls.lock().unwrap().push(NotifierCall::Trigger {
            kind: request.kind,
            source: request.source,
        });
        if let Some(error) = self.trigger_error.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(crate::services::NotificationTriggerResult {
            sent: true,
            skipped: false,
            reason: None,
        })
    }

    fn turn_end(
        &self,
        session_id: &str,
        turn_seq: u64,
        _summary: Option<&str>,
        _group_key: Option<String>,
    ) {
        self.calls.lock().unwrap().push(NotifierCall::TurnEnd {
            session_id: session_id.to_string(),
            turn_seq,
        });
    }

    fn waiting_input(&self, session_id: &str, _group_key: Option<String>) {
        self.calls
            .lock()
            .unwrap()
            .push(NotifierCall::WaitingInput(session_id.to_string()));
    }

    fn error(&self, session_id: &str, error_type: Option<&str>, _group_key: Option<String>) {
        self.calls.lock().unwrap().push(NotifierCall::Error {
            session_id: session_id.to_string(),
            error_type: error_type.map(str::to_string),
        });
    }

    fn session_exited(&self, session_id: &str, exit_code: i32, _group_key: Option<String>) {
        self.calls
            .lock()
            .unwrap()
            .push(NotifierCall::SessionExited {
                session_id: session_id.to_string(),
                exit_code,
            });
    }

    fn slow_tool(
        &self,
        session_id: &str,
        tool_name: &str,
        tool_use_id: Option<&str>,
        seconds: u64,
        _group_key: Option<String>,
    ) {
        self.calls.lock().unwrap().push(NotifierCall::SlowTool {
            session_id: session_id.to_string(),
            tool_name: tool_name.to_string(),
            tool_use_id: tool_use_id.map(str::to_string),
            seconds,
        });
    }
}
