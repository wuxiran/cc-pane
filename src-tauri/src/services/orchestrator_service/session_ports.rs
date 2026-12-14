//! 阶段 2.4：`SessionCreator` 端口。
//!
//! orchestrator 侧建会话（MCP `launch_task`、REST `/api/launch-task`、`open_terminal_tab`、
//! runner）唯一依赖 Tauri 的地方是 `TerminalBackendState::create_session_with_recovery(&AppHandle, …)`
//! （daemon 换代复检、YOLO pin、Claude 目录信任、钥匙串密钥推送、脱敏网关预检都靠句柄取服务），
//! 外加 Codex 启动后的 launch-history backfill（`run_launch_history_backfill` 要句柄读设置、emit）。
//! 端口只包这两处边界：deadline、取消、晚到成功回收、出生凭证落库仍在
//! `create_backend_session_with_deadline` 里，测试用假实现替换创建边界后照样走真实路径。
use super::*;
use crate::services::terminal_backend_state::CreatedTerminalSession;
use crate::utils::AppResult;

/// `run_launch_history_backfill` 除 `AppHandle` / `LaunchHistoryService` 以外的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LaunchHistoryBackfillRequest {
    pub(super) launch_id: String,
    pub(super) pty_session_id: String,
    pub(super) cli_tool: String,
    pub(super) runtime_kind: String,
    pub(super) wsl_distro: Option<String>,
    pub(super) project_path: String,
    pub(super) workspace_path: Option<String>,
    pub(super) after_ts: String,
}

pub(super) trait SessionCreator: Send + Sync {
    /// 阻塞调用（调用方放在 `spawn_blocking` 里）。`terminal` 是 AppState 持有的同一份
    /// 后端状态；返回的 `backend` 是实际建出会话的那个（daemon 掉线重连后可能是新后端），
    /// 凭证落库与超时回收都必须用它。
    fn create_session(
        &self,
        terminal: &TerminalBackendState,
        request: CoreCreateSessionRequest,
    ) -> AppResult<CreatedTerminalSession>;

    /// 后台补 Codex rollout id（不等待结果）。
    fn spawn_launch_history_backfill(
        &self,
        launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    );
}

/// 生产实现：只持有 `AppHandle`。
pub(super) struct TauriSessionCreator {
    app_handle: AppHandle,
}

impl TauriSessionCreator {
    pub(super) fn new(app_handle: AppHandle) -> Self {
        Self { app_handle }
    }
}

impl SessionCreator for TauriSessionCreator {
    fn create_session(
        &self,
        terminal: &TerminalBackendState,
        request: CoreCreateSessionRequest,
    ) -> AppResult<CreatedTerminalSession> {
        terminal.create_session_with_recovery(&self.app_handle, request)
    }

    fn spawn_launch_history_backfill(
        &self,
        launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    ) {
        tauri::async_runtime::spawn(crate::services::run_launch_history_backfill(
            self.app_handle.clone(),
            launch_history_service,
            request.launch_id,
            request.pty_session_id,
            request.cli_tool,
            request.runtime_kind,
            request.wsl_distro,
            request.project_path,
            request.workspace_path,
            request.after_ts,
        ));
    }
}

/// 本地 / WSL Codex 经 orchestrator 启动时不装 hook、不会自报 resume_session_id，
/// 需要后端兜底 backfill；resume 启动本就带 id，SSH 扫不到远端 rollout。
pub(super) fn needs_codex_launch_history_backfill(
    cli_tool: CliTool,
    resume_id: Option<&str>,
    runtime_kind: &str,
) -> bool {
    cli_tool == CliTool::Codex && resume_id.is_none() && matches!(runtime_kind, "local" | "wsl")
}

/// `launch_task` 的建会话步骤：先取 Codex launch-history backfill 的扫描起点，再建 PTY。
/// 起点必须早于 PTY spawn，否则 rollout 已生成但 mtime 早于扫描起点会被跳过。
/// 从 `launch_task` 拆出来只为可测（工具方法要 AppState），行为不变。
pub(super) async fn launch_session_with_backfill_start(
    sessions: Arc<dyn LaunchSessionBackend>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    request: CoreCreateSessionRequest,
    deferred_prompt: Option<String>,
    ready_timeout: std::time::Duration,
) -> std::result::Result<((String, Option<String>, ResolvedLaunchProvider), String), String> {
    let backfill_after_ts = chrono::Utc::now().to_rfc3339();
    let created = launch_session(
        sessions,
        session_restore_service,
        request,
        deferred_prompt,
        ready_timeout,
    )
    .await?;
    Ok((created, backfill_after_ts))
}

/// `launch_task` 建好会话、落 launch_history 行之后的 Codex 兜底回填：需要时按**实际启动目录**
/// 与建会话前取的起点派一次 backfill。返回是否派了。拆出来只为可测，行为不变。
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_codex_backfill_if_needed(
    backfill: &dyn LaunchHistoryBackfill,
    launch_history_service: Arc<LaunchHistoryService>,
    cli_tool: CliTool,
    resume_id: Option<&str>,
    runtime_kind: &str,
    wsl_distro: Option<&str>,
    launch_id: &str,
    pty_session_id: &str,
    project_path: &str,
    launch_cwd: &str,
    after_ts: &str,
) -> bool {
    if !needs_codex_launch_history_backfill(cli_tool, resume_id, runtime_kind) {
        return false;
    }
    // Match the actual launch directory; detection normalizes Windows/UNC/POSIX
    // representations without replacing workspace configuration metadata.
    backfill.spawn_launch_history_backfill(
        launch_history_service,
        LaunchHistoryBackfillRequest {
            launch_id: launch_id.to_string(),
            pty_session_id: pty_session_id.to_string(),
            cli_tool: "codex".to_string(),
            runtime_kind: runtime_kind.to_string(),
            wsl_distro: wsl_distro.map(str::to_string),
            project_path: project_path.to_string(),
            workspace_path: Some(launch_cwd.to_string()),
            after_ts: after_ts.to_string(),
        },
    );
    true
}

// ---- 桌面端的启动端口实现（docs/121 3.3）----

/// 桌面的建会话后端：`AppState` 的终端后端状态 + `SessionCreator`（Tauri 边界）。
#[derive(Clone)]
pub(super) struct DesktopSessionBackend {
    terminal_backend: Arc<TerminalBackendState>,
    session_creator: Arc<dyn SessionCreator>,
}

impl DesktopSessionBackend {
    pub(super) fn new(
        terminal_backend: Arc<TerminalBackendState>,
        session_creator: Arc<dyn SessionCreator>,
    ) -> Self {
        Self {
            terminal_backend,
            session_creator,
        }
    }

    pub(super) fn from_app_state(state: &AppState) -> Self {
        Self::new(
            state.terminal_backend.clone(),
            state.session_creator.clone(),
        )
    }
}

impl LaunchHistoryBackfill for DesktopSessionBackend {
    fn spawn_launch_history_backfill(
        &self,
        launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    ) {
        self.session_creator
            .spawn_launch_history_backfill(launch_history_service, request);
    }
}

impl LaunchSessionBackend for DesktopSessionBackend {
    fn backend(&self) -> Arc<dyn TerminalBackend> {
        self.terminal_backend.backend()
    }

    fn backend_kind(&self) -> TerminalBackendKind {
        self.terminal_backend.kind()
    }

    fn create_session(
        &self,
        request: CoreCreateSessionRequest,
    ) -> AppResult<CreatedTerminalSession> {
        self.session_creator
            .create_session(&self.terminal_backend, request)
    }
}

#[cfg(test)]
/// 只有 backfill 能力的 `SessionCreator` 视图（旧签名的包装函数用）。
struct CreatorBackfill<'a>(&'a dyn SessionCreator);

#[cfg(test)]
impl LaunchHistoryBackfill for CreatorBackfill<'_> {
    fn spawn_launch_history_backfill(
        &self,
        launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    ) {
        self.0
            .spawn_launch_history_backfill(launch_history_service, request);
    }
}

/// 桌面的 [`LaunchEnvironment`]：建会话后端 + `OrchestratorUi` 通告 + 测试构建里的步骤轨迹。
pub(super) struct DesktopLaunchEnvironment {
    sessions: DesktopSessionBackend,
    ui: Arc<dyn ports::OrchestratorUi>,
}

impl DesktopLaunchEnvironment {
    pub(super) fn from_app_state(state: &AppState) -> Self {
        Self {
            sessions: DesktopSessionBackend::from_app_state(state),
            ui: state.ui.clone(),
        }
    }
}

impl LaunchHistoryBackfill for DesktopLaunchEnvironment {
    fn spawn_launch_history_backfill(
        &self,
        launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    ) {
        self.sessions
            .spawn_launch_history_backfill(launch_history_service, request);
    }
}

impl LaunchSessionBackend for DesktopLaunchEnvironment {
    fn backend(&self) -> Arc<dyn TerminalBackend> {
        self.sessions.backend()
    }

    fn backend_kind(&self) -> TerminalBackendKind {
        self.sessions.backend_kind()
    }

    fn create_session(
        &self,
        request: CoreCreateSessionRequest,
    ) -> AppResult<CreatedTerminalSession> {
        self.sessions.create_session(request)
    }
}

impl LaunchEnvironment for DesktopLaunchEnvironment {
    fn announce_launch(&self, event: &OrchestratorLaunchEvent) -> std::result::Result<(), String> {
        self.ui.announce_launch(event)
    }

    fn observe_step(&self, step: &'static str) {
        launch_service::trace_step(step);
    }
}

// ---- 旧签名（`TerminalBackendState` + `SessionCreator`）的包装：open_terminal_tab 与
// 2.4 特征测试照旧调用（只有测试用的放在 `#[cfg(test)]` 下）----

#[cfg(test)]
/// 见 [`launch_session_with_backfill_start`]。
pub(super) async fn create_launch_session_with_backfill_start(
    terminal_backend: Arc<TerminalBackendState>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    session_creator: Arc<dyn SessionCreator>,
    request: CoreCreateSessionRequest,
    deferred_prompt: Option<String>,
    ready_timeout: std::time::Duration,
) -> std::result::Result<((String, Option<String>, ResolvedLaunchProvider), String), String> {
    launch_session_with_backfill_start(
        Arc::new(DesktopSessionBackend::new(
            terminal_backend,
            session_creator,
        )),
        session_restore_service,
        request,
        deferred_prompt,
        ready_timeout,
    )
    .await
}

#[cfg(test)]
/// 见 [`spawn_codex_backfill_if_needed`]。
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_codex_launch_history_backfill_if_needed(
    session_creator: &dyn SessionCreator,
    launch_history_service: Arc<LaunchHistoryService>,
    cli_tool: CliTool,
    resume_id: Option<&str>,
    runtime_kind: &str,
    wsl_distro: Option<&str>,
    launch_id: &str,
    pty_session_id: &str,
    project_path: &str,
    launch_cwd: &str,
    after_ts: &str,
) -> bool {
    spawn_codex_backfill_if_needed(
        &CreatorBackfill(session_creator),
        launch_history_service,
        cli_tool,
        resume_id,
        runtime_kind,
        wsl_distro,
        launch_id,
        pty_session_id,
        project_path,
        launch_cwd,
        after_ts,
    )
}

/// 见 [`launch_session`]。
pub(super) async fn create_launch_session(
    terminal_backend: Arc<TerminalBackendState>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    session_creator: Arc<dyn SessionCreator>,
    request: CoreCreateSessionRequest,
    deferred_prompt: Option<String>,
    ready_timeout: std::time::Duration,
) -> std::result::Result<(String, Option<String>, ResolvedLaunchProvider), String> {
    launch_session(
        Arc::new(DesktopSessionBackend::new(
            terminal_backend,
            session_creator,
        )),
        session_restore_service,
        request,
        deferred_prompt,
        ready_timeout,
    )
    .await
}

#[cfg(test)]
/// 见 [`create_session_with_deadline`]。
pub(super) async fn create_backend_session_with_deadline(
    terminal_backend: Arc<TerminalBackendState>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    session_creator: Arc<dyn SessionCreator>,
    request: CoreCreateSessionRequest,
) -> std::result::Result<
    (
        String,
        Arc<dyn TerminalBackend>,
        bool,
        Option<String>,
        ResolvedLaunchProvider,
    ),
    String,
> {
    create_session_with_deadline(
        Arc::new(DesktopSessionBackend::new(
            terminal_backend,
            session_creator,
        )),
        session_restore_service,
        request,
    )
    .await
}

/// 2.4 特征测试：假 `SessionCreator` 只替换「建会话」这一个边界，其余（deadline、
/// cancel_launch、晚到成功回收、凭证落库、resolved provider 回退）全走真实代码。
/// 两个可区分的后端：`terminal`（AppState 当前后端）与 `created`（创建者交回的后端），
/// 用来钉住每个动作落在哪一个后端上。
#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use crate::utils::AppError;
    use std::collections::{HashMap, VecDeque};
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

    const TERMINAL: &str = "terminal";
    const CREATED: &str = "created";
    const CREATOR: &str = "creator";

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Ev {
        /// 后端自己的 create（创建边界已被端口接管，不应出现）
        Create,
        Provenance(String),
        /// `None` = 普通 kill
        Kill(String, Option<KillReason>),
        Release(String),
        Cancel(String),
        PasteReady(String),
        Submit(String, String),
        /// 假创建者交回结果（成功或失败）的时刻
        CreatorReturned,
    }

    type EventTx = UnboundedSender<(&'static str, Ev)>;

    struct RecordingBackend {
        tag: &'static str,
        events: EventTx,
        claims: bool,
        omit_provenance: bool,
        paste_ready: AtomicBool,
    }

    impl RecordingBackend {
        fn new(tag: &'static str, events: &EventTx, claims: bool) -> Arc<Self> {
            Arc::new(Self {
                tag,
                events: events.clone(),
                claims,
                omit_provenance: false,
                paste_ready: AtomicBool::new(false),
            })
        }

        fn record(&self, event: Ev) {
            let _ = self.events.send((self.tag, event));
        }
    }

    impl TerminalBackend for RecordingBackend {
        fn create_session(&self, _request: CoreCreateSessionRequest) -> AppResult<String> {
            self.record(Ev::Create);
            Err(AppError::from("backend create must not be reached"))
        }

        fn write(&self, _session_id: &str, _data: &str) -> AppResult<()> {
            Ok(())
        }

        fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
            self.record(Ev::Submit(session_id.to_string(), text.to_string()));
            Ok(())
        }

        fn is_paste_ready(&self, session_id: &str) -> AppResult<bool> {
            self.record(Ev::PasteReady(session_id.to_string()));
            Ok(self.paste_ready.load(Ordering::SeqCst))
        }

        fn resize(&self, _session_id: &str, _cols: u16, _rows: u16) -> AppResult<()> {
            Ok(())
        }

        fn kill(&self, session_id: &str) -> AppResult<()> {
            self.record(Ev::Kill(session_id.to_string(), None));
            Ok(())
        }

        fn kill_with_reason(&self, session_id: &str, reason: KillReason) -> AppResult<()> {
            self.record(Ev::Kill(session_id.to_string(), Some(reason)));
            Ok(())
        }

        fn cancel_launch(&self, launch_id: &str) -> AppResult<()> {
            self.record(Ev::Cancel(launch_id.to_string()));
            Ok(())
        }

        fn release_session(&self, session_id: &str) -> AppResult<()> {
            self.record(Ev::Release(session_id.to_string()));
            Ok(())
        }

        fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
            Ok(Vec::new())
        }

        fn get_session_status(&self, _session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
            Ok(None)
        }

        fn get_session_output(
            &self,
            session_id: &str,
            _lines: usize,
        ) -> AppResult<cc_panes_core::services::terminal_service::SessionOutput> {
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
        ) -> AppResult<Option<cc_panes_core::models::TerminalReplaySnapshot>> {
            Ok(None)
        }

        fn claims_supported(&self) -> bool {
            self.claims
        }

        fn session_provenance(
            &self,
            session_id: &str,
        ) -> AppResult<Option<cc_panes_core::models::TerminalSessionProvenance>> {
            self.record(Ev::Provenance(session_id.to_string()));
            if self.omit_provenance {
                return Ok(None);
            }
            Ok(Some(cc_panes_core::models::TerminalSessionProvenance {
                session_id: session_id.to_string(),
                daemon_generation: 7,
                birth_nonce: format!("nonce-{}-{session_id}", self.tag),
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

    struct Scripted {
        session_id: &'static str,
        backend: Arc<dyn TerminalBackend>,
        reused_existing: bool,
        resolved_model_id: Option<&'static str>,
        resolved_provider_id: Option<&'static str>,
        resolved_account_id: Option<&'static str>,
    }

    fn fresh(session_id: &'static str, backend: Arc<dyn TerminalBackend>) -> Scripted {
        Scripted {
            session_id,
            backend,
            reused_existing: false,
            resolved_model_id: None,
            resolved_provider_id: None,
            resolved_account_id: None,
        }
    }

    /// 假创建者：按脚本交回结果，记录收到的 (terminal 指针, request)。
    struct ScriptedCreator {
        gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
        outcomes: Mutex<VecDeque<Result<Scripted, String>>>,
        calls: Mutex<Vec<(usize, CoreCreateSessionRequest)>>,
        backfills: Mutex<Vec<LaunchHistoryBackfillRequest>>,
        /// 每次 create 真正开始（闸门放行后）的墙钟时刻，代表 PTY spawn。
        created_at: Mutex<Vec<chrono::DateTime<chrono::Utc>>>,
        events: EventTx,
    }

    impl ScriptedCreator {
        fn new(events: &EventTx, outcomes: Vec<Result<Scripted, String>>) -> Arc<Self> {
            Arc::new(Self {
                gate: Mutex::new(None),
                outcomes: Mutex::new(outcomes.into()),
                calls: Mutex::new(Vec::new()),
                backfills: Mutex::new(Vec::new()),
                created_at: Mutex::new(Vec::new()),
                events: events.clone(),
            })
        }

        /// create 阻塞到返回的发送端被 drop 为止。
        fn gated(self: &Arc<Self>) -> std::sync::mpsc::Sender<()> {
            let (tx, rx) = std::sync::mpsc::channel();
            *self.gate.lock().unwrap_or_else(|e| e.into_inner()) = Some(rx);
            tx
        }

        fn calls(&self) -> Vec<(usize, CoreCreateSessionRequest)> {
            self.calls.lock().unwrap_or_else(|e| e.into_inner()).clone()
        }

        fn backfills(&self) -> Vec<LaunchHistoryBackfillRequest> {
            self.backfills
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }

        fn created_at(&self) -> Vec<chrono::DateTime<chrono::Utc>> {
            self.created_at
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }
    }

    impl SessionCreator for ScriptedCreator {
        fn create_session(
            &self,
            terminal: &TerminalBackendState,
            request: CoreCreateSessionRequest,
        ) -> AppResult<CreatedTerminalSession> {
            let gate = self.gate.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(gate) = gate {
                let _ = gate.recv();
            }
            self.created_at
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(chrono::Utc::now());
            // 把「建会话之前 / 之后」在墙钟上拉开，起点取错位置时比较结果确定。
            std::thread::sleep(std::time::Duration::from_millis(2));
            self.calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((terminal as *const TerminalBackendState as usize, request));
            let outcome = self
                .outcomes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pop_front()
                .expect("scripted outcome");
            let _ = self.events.send((CREATOR, Ev::CreatorReturned));
            let scripted = outcome.map_err(|message| AppError::from(message.as_str()))?;
            Ok(CreatedTerminalSession {
                session_id: scripted.session_id.to_string(),
                backend: scripted.backend,
                reused_existing: scripted.reused_existing,
                resolved_model_id: scripted.resolved_model_id.map(str::to_string),
                resolved_account_id: scripted.resolved_account_id.map(str::to_string),
                resolved_provider_id: scripted.resolved_provider_id.map(str::to_string),
            })
        }

        fn spawn_launch_history_backfill(
            &self,
            _launch_history_service: Arc<LaunchHistoryService>,
            request: LaunchHistoryBackfillRequest,
        ) {
            self.backfills
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(request);
        }
    }

    fn drain(rx: &mut UnboundedReceiver<(&'static str, Ev)>) -> Vec<(&'static str, Ev)> {
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        events
    }

    /// 让已排队的后台任务（含 spawn_blocking）跑完，再收尾残余事件。
    async fn settle(rx: &mut UnboundedReceiver<(&'static str, Ev)>) -> Vec<(&'static str, Ev)> {
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        let _ = tokio::task::spawn_blocking(|| ()).await;
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        drain(rx)
    }

    fn provider_request() -> CoreCreateSessionRequest {
        let mut request = launch_prompt_test_request();
        request.provider_id = Some("req-provider".to_string());
        request.provider_account_id = Some("req-account".to_string());
        request
    }

    fn state_ptr(state: &Arc<TerminalBackendState>) -> usize {
        Arc::as_ptr(state) as usize
    }

    #[tokio::test]
    async fn created_backend_owns_provenance_and_resolved_provider_falls_back_per_field() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let terminal = RecordingBackend::new(TERMINAL, &tx, false);
        let created = RecordingBackend::new(CREATED, &tx, true);
        let state = Arc::new(TerminalBackendState::new(terminal));
        let (restore, _tmp) = make_session_restore_service();
        let creator = ScriptedCreator::new(
            &tx,
            vec![Ok(Scripted {
                resolved_model_id: Some("model-1"),
                resolved_provider_id: Some("resolved-provider"),
                ..fresh("created-1", created.clone())
            })],
        );

        let (session_id, backend, reused, model, resolved) =
            match create_backend_session_with_deadline(
                state.clone(),
                Some(restore.clone()),
                creator.clone(),
                provider_request(),
            )
            .await
            {
                Ok(result) => result,
                Err(error) => panic!("create failed: {error}"),
            };

        assert_eq!(session_id, "created-1");
        let created_dyn: Arc<dyn TerminalBackend> = created.clone();
        assert!(
            Arc::ptr_eq(&backend, &created_dyn),
            "必须交回创建者给的后端（daemon 重连后的新后端），不是 AppState 当前后端"
        );
        assert!(!reused);
        assert_eq!(model.as_deref(), Some("model-1"));
        assert_eq!(
            resolved,
            ResolvedLaunchProvider {
                provider_id: Some("resolved-provider".to_string()),
                account_id: Some("req-account".to_string()),
            },
            "供应商取后端报的，账号后端没报就退回请求里的"
        );

        // 创建边界只调一次，拿到的是 AppState 的那份后端状态和原始请求（未被 resolved 改写）。
        let calls = creator.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, state_ptr(&state));
        assert_eq!(calls[0].1.launch_id.as_deref(), Some("launch-id"));
        assert_eq!(calls[0].1.provider_id.as_deref(), Some("req-provider"));

        // 凭证从创建者的后端取，观测行带上 resolved 那一对。
        let rows = restore.load_sessions().expect("load sessions");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].session_id, "created-1");
        assert_eq!(rows[0].provider_id.as_deref(), Some("resolved-provider"));
        assert_eq!(rows[0].provider_account_id.as_deref(), Some("req-account"));
        assert_eq!(rows[0].daemon_generation, Some(7));
        assert_eq!(
            rows[0].birth_nonce.as_deref(),
            Some("nonce-created-created-1")
        );
        assert!(restore
            .list_sessions_missing_provenance()
            .expect("missing")
            .is_empty());

        assert_eq!(
            drain(&mut rx),
            vec![
                (CREATOR, Ev::CreatorReturned),
                (CREATED, Ev::Provenance("created-1".to_string())),
            ],
            "AppState 当前后端不能被碰（既不 create 也不查凭证）"
        );
    }

    #[tokio::test]
    async fn reused_session_persists_provenance_without_initial_observation() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let terminal = RecordingBackend::new(TERMINAL, &tx, false);
        let created = RecordingBackend::new(CREATED, &tx, true);
        let state = Arc::new(TerminalBackendState::new(terminal));
        let (restore, _tmp) = make_session_restore_service();
        let creator = ScriptedCreator::new(
            &tx,
            vec![Ok(Scripted {
                reused_existing: true,
                ..fresh("reused-1", created.clone())
            })],
        );

        let (session_id, _, reused, _, resolved) = match create_backend_session_with_deadline(
            state,
            Some(restore.clone()),
            creator,
            provider_request(),
        )
        .await
        {
            Ok(result) => result,
            Err(error) => panic!("create failed: {error}"),
        };

        assert_eq!(session_id, "reused-1");
        assert!(reused);
        assert_eq!(
            resolved,
            ResolvedLaunchProvider {
                provider_id: Some("req-provider".to_string()),
                account_id: Some("req-account".to_string()),
            }
        );
        assert!(
            restore.load_sessions().expect("load").is_empty(),
            "复用既有会话不写初始观测行"
        );
        assert_eq!(
            drain(&mut rx),
            vec![
                (CREATOR, Ev::CreatorReturned),
                (CREATED, Ev::Provenance("reused-1".to_string())),
            ]
        );

        // 复用的会话本来就有观测行（由当初建它的那次写入）。补上这两行观测后，凭证行是否
        // 真的落库由「缺凭证列表」判定：reused-1 必须不在里面；对照组 other-1 没有凭证行，
        // 必须在里面——证明查询本身有效，不是空表恒为空。
        let provenance = created
            .session_provenance("reused-1")
            .expect("provenance")
            .expect("some provenance");
        for session_id in ["reused-1", "other-1"] {
            let observation = cc_panes_core::models::SavedSession::from_creation(
                &provider_request(),
                &cc_panes_core::models::TerminalSessionProvenance {
                    session_id: session_id.to_string(),
                    ..provenance.clone()
                },
            )
            .expect("observation");
            restore
                .save_initial_observation(&cc_panes_core::models::SavedSession {
                    session_id: session_id.to_string(),
                    ..observation
                })
                .expect("save observation");
        }
        assert_eq!(
            restore
                .list_sessions_missing_provenance()
                .expect("missing provenance"),
            vec!["other-1".to_string()],
            "复用会话的出生凭证必须已落库"
        );
    }

    /// fail-closed 清理落在创建者的后端上：新建 → kill，复用 → 只 release。
    #[tokio::test]
    async fn provenance_failure_cleans_up_on_created_backend() {
        for (reused_existing, expected) in [
            (
                false,
                Ev::Kill("created-1".to_string(), Some(KillReason::Unknown)),
            ),
            (true, Ev::Release("created-1".to_string())),
        ] {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let terminal = RecordingBackend::new(TERMINAL, &tx, true);
            let created = Arc::new(RecordingBackend {
                omit_provenance: true,
                ..Arc::into_inner(RecordingBackend::new(CREATED, &tx, true)).unwrap()
            });
            let state = Arc::new(TerminalBackendState::new(terminal));
            let (restore, _tmp) = make_session_restore_service();
            let creator = ScriptedCreator::new(
                &tx,
                vec![Ok(Scripted {
                    reused_existing,
                    ..fresh("created-1", created)
                })],
            );

            let error = match create_backend_session_with_deadline(
                state,
                Some(restore.clone()),
                creator,
                launch_prompt_test_request(),
            )
            .await
            {
                Ok((session_id, ..)) => panic!("must fail closed, got {session_id}"),
                Err(error) => error,
            };

            assert!(error.contains("provenance"), "unexpected error: {error}");
            assert!(restore.load_sessions().expect("load").is_empty());
            assert_eq!(
                drain(&mut rx),
                vec![
                    (CREATOR, Ev::CreatorReturned),
                    (CREATED, Ev::Provenance("created-1".to_string())),
                    (CREATED, expected),
                ],
                "reused_existing={reused_existing}"
            );
        }
    }

    #[tokio::test]
    async fn creator_error_propagates_without_side_effects() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let terminal = RecordingBackend::new(TERMINAL, &tx, true);
        let state = Arc::new(TerminalBackendState::new(terminal));
        let (restore, _tmp) = make_session_restore_service();
        let creator = ScriptedCreator::new(&tx, vec![Err("daemon unreachable".to_string())]);

        let error = match create_launch_session(
            state,
            Some(restore.clone()),
            creator,
            launch_prompt_test_request(),
            Some("first\nsecond".to_string()),
            std::time::Duration::ZERO,
        )
        .await
        {
            Ok((session_id, ..)) => panic!("must fail, got {session_id}"),
            Err(error) => error,
        };

        assert!(error.contains("daemon unreachable"), "unexpected: {error}");
        assert!(restore.load_sessions().expect("load").is_empty());
        assert_eq!(
            settle(&mut rx).await,
            vec![(CREATOR, Ev::CreatorReturned)],
            "创建失败不 cancel、不 kill、不做就绪探测"
        );
    }

    /// 跑一次必然超时的创建：创建者卡在闸门上，跨过 deadline 拿到错误后才放行。
    async fn run_creator_timeout(
        request: CoreCreateSessionRequest,
        late: Result<Scripted, String>,
        tx: &EventTx,
        terminal: Arc<RecordingBackend>,
    ) -> (String, Arc<SessionRestoreService>, tempfile::TempDir) {
        let state = Arc::new(TerminalBackendState::new(terminal));
        let (restore, tmp) = make_session_restore_service();
        let creator = ScriptedCreator::new(tx, vec![late]);
        let gate = creator.gated();

        let mut launch = tokio::spawn(create_backend_session_with_deadline(
            state,
            Some(restore.clone()),
            creator,
            request,
        ));
        tokio::task::yield_now().await;
        // 差 1ms 到 deadline：仍在等待；恰好到 deadline：超时返回。
        tokio::time::advance(CREATE_LAUNCH_DEADLINE - std::time::Duration::from_millis(1)).await;
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        assert!(!launch.is_finished(), "deadline 之前不能超时");
        tokio::time::advance(std::time::Duration::from_millis(1)).await;
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        // 先断言再 await：deadline 变长时创建者仍卡在闸门上，直接 await 会挂死。
        assert!(launch.is_finished(), "恰好到 deadline 必须超时返回");
        let error = match (&mut launch).await.expect("launch task joins") {
            Err(error) => error,
            Ok((session_id, ..)) => {
                panic!("gated creator must trip the deadline, got {session_id}")
            }
        };
        drop(gate);
        (error, restore, tmp)
    }

    async fn recv_until(
        rx: &mut UnboundedReceiver<(&'static str, Ev)>,
        done: impl Fn(&[(&'static str, Ev)]) -> bool,
    ) -> Vec<(&'static str, Ev)> {
        // 有界等待（真实时间 ≈5s）：回收动作落错后端时测试要失败而不是挂死。
        // 用 spawn_blocking 里的真实 sleep 让出，不碰被 `start_paused` 冻结的 tokio 时钟。
        let mut events = Vec::new();
        for _ in 0..500 {
            events.extend(drain(rx));
            if done(&events) {
                break;
            }
            let _ = tokio::task::spawn_blocking(|| {
                std::thread::sleep(std::time::Duration::from_millis(10))
            })
            .await;
        }
        assert!(done(&events), "等待的回收动作没有出现: {events:?}");
        events.extend(settle(rx).await);
        events
    }

    fn has(events: &[(&'static str, Ev)], tag: &str, event: &Ev) -> bool {
        events.iter().any(|(t, e)| *t == tag && e == event)
    }

    /// 新建会话晚到：cancel_launch 发给 AppState 当前后端，晚到的会话在**创建者的后端**上
    /// 按 LaunchTimeout 杀掉；晚到成功不落凭证（不查 provenance、不写行）。
    #[tokio::test(start_paused = true)]
    async fn timeout_cancels_on_terminal_and_kills_late_fresh_session_on_created_backend() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let terminal = RecordingBackend::new(TERMINAL, &tx, true);
        let created = RecordingBackend::new(CREATED, &tx, true);
        let (error, restore, _tmp) = run_creator_timeout(
            launch_prompt_test_request(),
            Ok(fresh("late-1", created)),
            &tx,
            terminal,
        )
        .await;

        assert!(error.starts_with("[LAUNCH_TIMEOUT]"), "unexpected: {error}");
        let kill = Ev::Kill("late-1".to_string(), Some(KillReason::LaunchTimeout));
        let cancel = Ev::Cancel("launch-id".to_string());
        let events = recv_until(&mut rx, |events| {
            has(events, CREATED, &kill) && has(events, TERMINAL, &cancel)
        })
        .await;

        let mut others: Vec<_> = events
            .iter()
            .filter(|(tag, event)| {
                !(*tag == CREATED && *event == kill)
                    && !(*tag == TERMINAL && *event == cancel)
                    && *event != Ev::CreatorReturned
            })
            .collect();
        others.dedup();
        assert!(
            others.is_empty(),
            "多余动作: {others:?}（全部事件 {events:?}）"
        );
        assert!(restore.load_sessions().expect("load").is_empty());
    }

    /// 复用会话晚到：只在创建者的后端上 release，绝不 kill 用户的活会话。
    #[tokio::test(start_paused = true)]
    async fn timeout_releases_late_reused_session_on_created_backend() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let terminal = RecordingBackend::new(TERMINAL, &tx, true);
        let created = RecordingBackend::new(CREATED, &tx, true);
        let (error, _restore, _tmp) = run_creator_timeout(
            launch_prompt_test_request(),
            Ok(Scripted {
                reused_existing: true,
                ..fresh("late-1", created)
            }),
            &tx,
            terminal,
        )
        .await;

        assert!(error.starts_with("[LAUNCH_TIMEOUT]"), "unexpected: {error}");
        let release = Ev::Release("late-1".to_string());
        let cancel = Ev::Cancel("launch-id".to_string());
        let events = recv_until(&mut rx, |events| {
            has(events, CREATED, &release) && has(events, TERMINAL, &cancel)
        })
        .await;
        assert!(
            !events
                .iter()
                .any(|(_, event)| matches!(event, Ev::Kill(..) | Ev::Provenance(_))),
            "复用路径不能 kill，也不能落凭证: {events:?}"
        );
    }

    /// 请求没带 launch_id 时没有可取消的 launch：不发 cancel，晚到会话照样回收。
    #[tokio::test(start_paused = true)]
    async fn timeout_without_launch_id_skips_cancel_but_still_reclaims() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let terminal = RecordingBackend::new(TERMINAL, &tx, true);
        let created = RecordingBackend::new(CREATED, &tx, true);
        let mut request = launch_prompt_test_request();
        request.launch_id = None;
        let (error, _restore, _tmp) =
            run_creator_timeout(request, Ok(fresh("late-1", created)), &tx, terminal).await;

        assert!(error.starts_with("[LAUNCH_TIMEOUT]"), "unexpected: {error}");
        let kill = Ev::Kill("late-1".to_string(), Some(KillReason::LaunchTimeout));
        let events = recv_until(&mut rx, |events| has(events, CREATED, &kill)).await;
        assert!(
            !events
                .iter()
                .any(|(_, event)| matches!(event, Ev::Cancel(_))),
            "{events:?}"
        );
    }

    /// 晚到的是失败：只有 cancel，没有任何回收动作。
    #[tokio::test(start_paused = true)]
    async fn timeout_with_late_failure_only_cancels() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let terminal = RecordingBackend::new(TERMINAL, &tx, true);
        let (error, _restore, _tmp) = run_creator_timeout(
            launch_prompt_test_request(),
            Err("late boom".to_string()),
            &tx,
            terminal,
        )
        .await;

        assert!(error.starts_with("[LAUNCH_TIMEOUT]"), "unexpected: {error}");
        let cancel = Ev::Cancel("launch-id".to_string());
        let events = recv_until(&mut rx, |events| {
            has(events, CREATOR, &Ev::CreatorReturned) && has(events, TERMINAL, &cancel)
        })
        .await;
        assert!(
            !events
                .iter()
                .any(|(_, event)| matches!(event, Ev::Kill(..) | Ev::Release(_))),
            "{events:?}"
        );
    }

    /// 多行 prompt 就绪：就绪探测与提交都走 AppState 当前后端（现状，2.4 不改）。
    #[tokio::test]
    async fn deferred_prompt_submits_through_terminal_backend_when_ready() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let terminal = RecordingBackend::new(TERMINAL, &tx, false);
        terminal.paste_ready.store(true, Ordering::SeqCst);
        let created = RecordingBackend::new(CREATED, &tx, false);
        let state = Arc::new(TerminalBackendState::new(terminal));
        let creator = ScriptedCreator::new(&tx, vec![Ok(fresh("created-1", created))]);

        let (session_id, _, _) = create_launch_session(
            state,
            None,
            creator.clone(),
            launch_prompt_test_request(),
            Some("first\nsecond".to_string()),
            std::time::Duration::ZERO,
        )
        .await
        .expect("ready launch");

        assert_eq!(session_id, "created-1");
        assert_eq!(creator.calls()[0].1.initial_prompt, None);
        assert_eq!(
            settle(&mut rx).await,
            vec![
                (CREATOR, Ev::CreatorReturned),
                (TERMINAL, Ev::PasteReady("created-1".to_string())),
                (
                    TERMINAL,
                    Ev::Submit("created-1".to_string(), "first\nsecond".to_string())
                ),
            ]
        );
    }

    /// 多行 prompt 等不到就绪：杀掉旧会话（现状：走 AppState 当前后端的普通 kill），
    /// 再经创建者以位置参数 prompt 重建一次。
    #[tokio::test]
    async fn deferred_prompt_timeout_recreates_through_creator_with_positional_prompt() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let terminal = RecordingBackend::new(TERMINAL, &tx, false);
        let created = RecordingBackend::new(CREATED, &tx, false);
        let state = Arc::new(TerminalBackendState::new(terminal));
        let creator = ScriptedCreator::new(
            &tx,
            vec![
                Ok(fresh("created-1", created.clone())),
                Ok(fresh("created-2", created)),
            ],
        );

        let (session_id, _, _) = create_launch_session(
            state.clone(),
            None,
            creator.clone(),
            launch_prompt_test_request(),
            Some("first\nsecond".to_string()),
            std::time::Duration::ZERO,
        )
        .await
        .expect("fallback launch");

        assert_eq!(session_id, "created-2");
        let calls = creator.calls();
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|(ptr, _)| *ptr == state_ptr(&state)));
        assert_eq!(calls[0].1.initial_prompt, None);
        assert_eq!(calls[1].1.initial_prompt.as_deref(), Some("first\nsecond"));
        assert_eq!(
            settle(&mut rx).await,
            vec![
                (CREATOR, Ev::CreatorReturned),
                (TERMINAL, Ev::PasteReady("created-1".to_string())),
                (TERMINAL, Ev::Kill("created-1".to_string(), None)),
                (CREATOR, Ev::CreatorReturned),
            ]
        );
    }

    #[test]
    fn create_launch_deadline_is_fifty_seconds() {
        assert_eq!(CREATE_LAUNCH_DEADLINE, std::time::Duration::from_secs(50));
    }

    /// 精确边界：49.999s 时仍在等创建者——不返回、不 cancel、不回收；恰好 50s 时
    /// 返回 `[LAUNCH_TIMEOUT]`（错误里带 50000ms）并向 AppState 当前后端 cancel。
    #[tokio::test(start_paused = true)]
    async fn launch_deadline_fires_exactly_at_fifty_seconds() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let terminal = RecordingBackend::new(TERMINAL, &tx, true);
        let created = RecordingBackend::new(CREATED, &tx, true);
        let state = Arc::new(TerminalBackendState::new(terminal));
        let creator = ScriptedCreator::new(&tx, vec![Ok(fresh("late-1", created))]);
        let gate = creator.gated();

        let mut launch = tokio::spawn(create_backend_session_with_deadline(
            state,
            None,
            creator,
            launch_prompt_test_request(),
        ));
        tokio::task::yield_now().await;

        tokio::time::advance(std::time::Duration::from_millis(49_999)).await;
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        assert!(!launch.is_finished(), "49.999s 时不能超时");
        assert_eq!(
            drain(&mut rx),
            vec![],
            "deadline 之前不能有任何 cancel / 回收"
        );

        tokio::time::advance(std::time::Duration::from_millis(1)).await;
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        // 先断言再 await：deadline 变长时创建者仍卡在闸门上，直接 await 会挂死。
        assert!(launch.is_finished(), "恰好 50s 必须超时返回");
        let error = match (&mut launch).await.expect("launch task joins") {
            Err(error) => error,
            Ok((session_id, ..)) => panic!("must time out at 50s, got {session_id}"),
        };
        assert_eq!(error, "[LAUNCH_TIMEOUT] Terminal launch exceeded 50000ms");
        let cancel = Ev::Cancel("launch-id".to_string());
        drop(gate);
        let events = recv_until(&mut rx, |events| has(events, TERMINAL, &cancel)).await;
        assert!(has(&events, TERMINAL, &cancel), "{events:?}");
    }

    fn runner_profile() -> cc_panes_core::models::RunnerProfile {
        cc_panes_core::models::RunnerProfile {
            id: "runner-1".to_string(),
            project_path: "/tmp/project".to_string(),
            workspace_name: Some("ws".to_string()),
            name: "dev".to_string(),
            command: "npm run dev".to_string(),
            cwd: "/tmp/project/web".to_string(),
            runtime_kind: "local".to_string(),
            wsl_distro: None,
            ssh_machine_id: None,
            env: HashMap::from([("PORT".to_string(), "3000".to_string())]),
            expected_ports: Vec::new(),
            tool_hint: None,
            last_started_at: None,
            created_at: "2026-12-13T00:00:00Z".to_string(),
            updated_at: "2026-12-13T00:00:00Z".to_string(),
        }
    }

    fn runner_terminal(
        terminal: Arc<RecordingBackend>,
        restore: Arc<SessionRestoreService>,
        creator: Arc<ScriptedCreator>,
    ) -> (
        super::super::runner_tools::AppRunnerTerminal,
        Arc<TerminalBackendState>,
    ) {
        let state = Arc::new(TerminalBackendState::new(terminal));
        (
            super::super::runner_tools::AppRunnerTerminal {
                backend: state.clone(),
                session_restore_service: restore,
                session_creator: creator,
            },
            state,
        )
    }

    /// runner 建 shell 会话经创建者端口：请求按 profile 拼好交给 AppState 那份后端状态，
    /// 凭证在**创建者交回的后端**上取并落库，返回创建者给的 session id。
    #[test]
    fn runner_terminal_creates_through_creator_and_persists_on_created_backend() {
        use super::super::runner_tools::RunnerTerminal;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let terminal = RecordingBackend::new(TERMINAL, &tx, true);
        let created = RecordingBackend::new(CREATED, &tx, true);
        let (restore, _tmp) = make_session_restore_service();
        let creator = ScriptedCreator::new(&tx, vec![Ok(fresh("runner-pty", created))]);
        let (runner, state) = runner_terminal(terminal, restore.clone(), creator.clone());

        let session_id = runner
            .create_shell_session(&runner_profile(), &local_runtime())
            .expect("runner session");

        assert_eq!(session_id, "runner-pty");
        let calls = creator.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, state_ptr(&state));
        let request = &calls[0].1;
        assert_eq!(request.launch_id, None);
        assert_eq!(request.project_path, "/tmp/project/web");
        assert_eq!(request.launch_cwd, None);
        assert_eq!(request.workspace_name.as_deref(), Some("ws"));
        assert_eq!(request.cli_tool, CliTool::None);
        assert!(!request.launch_claude);
        assert!(request.skip_mcp);
        assert_eq!(request.initial_prompt, None);
        assert_eq!(
            request.extra_env,
            Some(HashMap::from([("PORT".to_string(), "3000".to_string())]))
        );
        assert!(request.ssh.is_none() && request.wsl.is_none());
        assert_eq!((request.cols, request.rows), (120, 30));

        let rows = restore.load_sessions().expect("load");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].session_id, "runner-pty");
        assert_eq!(
            rows[0].birth_nonce.as_deref(),
            Some("nonce-created-runner-pty")
        );
        assert!(restore
            .list_sessions_missing_provenance()
            .expect("missing")
            .is_empty());
        assert_eq!(
            drain(&mut rx),
            vec![
                (CREATOR, Ev::CreatorReturned),
                (CREATED, Ev::Provenance("runner-pty".to_string())),
            ],
            "AppState 当前后端不能被碰"
        );
    }

    /// 凭证缺失：fail-closed，在创建者的后端上杀掉新建的 runner 会话，错误抛给调用方。
    #[test]
    fn runner_terminal_provenance_failure_kills_on_created_backend() {
        use super::super::runner_tools::RunnerTerminal;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let terminal = RecordingBackend::new(TERMINAL, &tx, true);
        let created = Arc::new(RecordingBackend {
            omit_provenance: true,
            ..Arc::into_inner(RecordingBackend::new(CREATED, &tx, true)).unwrap()
        });
        let (restore, _tmp) = make_session_restore_service();
        let creator = ScriptedCreator::new(&tx, vec![Ok(fresh("runner-pty", created))]);
        let (runner, _state) = runner_terminal(terminal, restore.clone(), creator);

        let error = runner
            .create_shell_session(&runner_profile(), &local_runtime())
            .expect_err("must fail closed");

        assert!(error.contains("provenance"), "unexpected: {error}");
        assert!(restore.load_sessions().expect("load").is_empty());
        assert_eq!(
            drain(&mut rx),
            vec![
                (CREATOR, Ev::CreatorReturned),
                (CREATED, Ev::Provenance("runner-pty".to_string())),
                (
                    CREATED,
                    Ev::Kill("runner-pty".to_string(), Some(KillReason::Unknown))
                ),
            ]
        );
    }

    #[test]
    fn runner_terminal_creator_error_propagates_without_side_effects() {
        use super::super::runner_tools::RunnerTerminal;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let terminal = RecordingBackend::new(TERMINAL, &tx, true);
        let (restore, _tmp) = make_session_restore_service();
        let creator = ScriptedCreator::new(&tx, vec![Err("daemon unreachable".to_string())]);
        let (runner, _state) = runner_terminal(terminal, restore.clone(), creator);

        let error = runner
            .create_shell_session(&runner_profile(), &local_runtime())
            .expect_err("must fail");

        assert!(error.contains("daemon unreachable"), "unexpected: {error}");
        assert!(restore.load_sessions().expect("load").is_empty());
        assert_eq!(drain(&mut rx), vec![(CREATOR, Ev::CreatorReturned)]);
    }

    fn launch_history_service() -> Arc<LaunchHistoryService> {
        let db = Arc::new(cc_panes_core::repository::Database::new_fallback().expect("db"));
        Arc::new(LaunchHistoryService::new(Arc::new(
            cc_panes_core::repository::HistoryRepository::new(db),
        )))
    }

    /// `launch_task` 的两个可测步骤串起来：建会话前取的起点 + 实际启动目录，原样进
    /// 唯一一次 backfill 请求。`launch_task` 本身要 AppState，留给 2.6。
    #[tokio::test]
    async fn codex_launch_backfill_uses_launch_cwd_and_pre_creation_timestamp() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let terminal = RecordingBackend::new(TERMINAL, &tx, false);
        let created = RecordingBackend::new(CREATED, &tx, false);
        let state = Arc::new(TerminalBackendState::new(terminal));
        let creator = ScriptedCreator::new(&tx, vec![Ok(fresh("codex-pty", created))]);
        let mut request = launch_prompt_test_request();
        request.launch_cwd = Some("/tmp/project/sub".to_string());

        let ((session_id, _, _), after_ts) = create_launch_session_with_backfill_start(
            state,
            None,
            creator.clone(),
            request,
            None,
            std::time::Duration::ZERO,
        )
        .await
        .expect("launch");

        assert_eq!(session_id, "codex-pty");
        let created_at = creator.created_at();
        assert_eq!(created_at.len(), 1);
        let after = chrono::DateTime::parse_from_rfc3339(&after_ts).expect("rfc3339 after_ts");
        assert!(
            after <= created_at[0],
            "backfill 起点必须早于建会话: after_ts={after_ts} created_at={}",
            created_at[0]
        );

        let spawned = spawn_codex_launch_history_backfill_if_needed(
            creator.as_ref(),
            launch_history_service(),
            CliTool::Codex,
            None,
            "wsl",
            Some("Ubuntu"),
            "child-launch",
            &session_id,
            "/tmp/project",
            "/tmp/project/sub",
            &after_ts,
        );

        assert!(spawned);
        assert_eq!(
            creator.backfills(),
            vec![LaunchHistoryBackfillRequest {
                launch_id: "child-launch".to_string(),
                pty_session_id: "codex-pty".to_string(),
                cli_tool: "codex".to_string(),
                runtime_kind: "wsl".to_string(),
                wsl_distro: Some("Ubuntu".to_string()),
                project_path: "/tmp/project".to_string(),
                workspace_path: Some("/tmp/project/sub".to_string()),
                after_ts: after_ts.clone(),
            }]
        );
    }

    #[test]
    fn launch_backfill_is_not_spawned_when_not_needed() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let creator = ScriptedCreator::new(&tx, Vec::new());
        for (cli_tool, resume_id, runtime_kind) in [
            (CliTool::Claude, None, "local"),
            (CliTool::Codex, Some("rollout-1"), "local"),
            (CliTool::Codex, None, "ssh"),
        ] {
            assert!(!spawn_codex_launch_history_backfill_if_needed(
                creator.as_ref(),
                launch_history_service(),
                cli_tool,
                resume_id,
                runtime_kind,
                None,
                "child-launch",
                "pty-1",
                "/tmp/project",
                "/tmp/project",
                "2026-12-13T00:00:00Z",
            ));
        }
        assert!(creator.backfills().is_empty());
    }

    #[test]
    fn codex_backfill_only_for_fresh_local_or_wsl_codex() {
        assert!(needs_codex_launch_history_backfill(
            CliTool::Codex,
            None,
            "local"
        ));
        assert!(needs_codex_launch_history_backfill(
            CliTool::Codex,
            None,
            "wsl"
        ));
        assert!(!needs_codex_launch_history_backfill(
            CliTool::Codex,
            None,
            "ssh"
        ));
        assert!(!needs_codex_launch_history_backfill(
            CliTool::Codex,
            Some("rollout-1"),
            "local"
        ));
        assert!(!needs_codex_launch_history_backfill(
            CliTool::Claude,
            None,
            "local"
        ));
        assert!(!needs_codex_launch_history_backfill(
            CliTool::None,
            None,
            "wsl"
        ));
    }
}
