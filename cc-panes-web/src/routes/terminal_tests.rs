use std::sync::{Arc, Mutex};

use cc_panes_core::{
    models::{SavedSession, TerminalBufferMode, WslLaunchInfo},
    services::{
        terminal_service::SessionStatus, FileSystemService, HistoryService, LaunchHistoryService,
        LayoutSnapshotService, McpConfigService, PlanService, ProcessMonitorService,
        ProjectService, ProviderService, RunnerService, SessionRestoreService, SettingsService,
        SharedMcpService, SpecService, SshCredentialService, SshMachineService, TaskBindingService,
        TerminalBackend, TodoService, WorkspaceService, WorktreeService,
    },
    utils::{error::AppError, AppPaths, AppResult},
};
use serde_json::json;

use super::*;
use crate::ws_emitter::WsEmitter;

#[derive(Default)]
struct MockTerminalBackend {
    created: Mutex<Vec<CoreCreateSessionRequest>>,
    created_session_id: Mutex<Option<String>>,
    resolved_model_id: Mutex<Option<String>>,
    resolved_account_id: Mutex<Option<String>>,
    resolved_provider_id: Mutex<Option<String>>,
    create_error: Mutex<Option<AppError>>,
    writes: Mutex<Vec<(String, String)>>,
    submits: Mutex<Vec<(String, String)>>,
    resizes: Mutex<Vec<(String, u16, u16)>>,
    kills: Mutex<Vec<String>>,
    kill_reasons: Mutex<Vec<KillReason>>,
    kill_error: Mutex<Option<AppError>>,
    issued_resume_id: Mutex<Option<String>>,
    output_requests: Mutex<Vec<(String, usize)>>,
    snapshot_requests: Mutex<Vec<String>>,
    /// None = 走 trait 默认实现（不支持 checkpoint）；Some(v) = 返回 Ok(v)。
    recovery: Mutex<Option<Option<TerminalRecoverySnapshot>>>,
    claims_supported: bool,
    adoption_snapshot_error: Mutex<Option<AppError>>,
    adoption_owner: Mutex<Option<String>>,
    adopted: Mutex<Vec<String>>,
    force_adopted: Mutex<Vec<String>>,
    releases: Mutex<Vec<String>>,
    provenance: Mutex<Option<cc_panes_core::models::TerminalSessionProvenance>>,
}

impl TerminalBackend for MockTerminalBackend {
    fn create_session(&self, request: CoreCreateSessionRequest) -> AppResult<String> {
        self.created.lock().unwrap().push(request);
        if let Some(error) = self.create_error.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(self
            .created_session_id
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| "created-session".to_string()))
    }

    fn create_session_with_outcome(
        &self,
        request: CoreCreateSessionRequest,
    ) -> AppResult<CreateSessionOutcome> {
        let expected_session_id = request.expected_saved_session_id.clone();
        let requested_model_id = request.model_id.clone();
        let session_id = self.create_session(request)?;
        Ok(CreateSessionOutcome {
            reused_existing: expected_session_id.as_deref() == Some(session_id.as_str()),
            session_id,
            resolved_model_id: self
                .resolved_model_id
                .lock()
                .unwrap()
                .clone()
                .or(requested_model_id),
            resolved_account_id: self.resolved_account_id.lock().unwrap().clone(),
            resolved_provider_id: self.resolved_provider_id.lock().unwrap().clone(),
            issued_resume_id: self.issued_resume_id.lock().unwrap().clone(),
            launch_warnings: Vec::new(),
        })
    }

    fn write(&self, session_id: &str, data: &str) -> AppResult<()> {
        self.writes
            .lock()
            .unwrap()
            .push((session_id.to_string(), data.to_string()));
        Ok(())
    }

    fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
        self.submits
            .lock()
            .unwrap()
            .push((session_id.to_string(), text.to_string()));
        Ok(())
    }

    fn resize(&self, session_id: &str, cols: u16, rows: u16) -> AppResult<()> {
        self.resizes
            .lock()
            .unwrap()
            .push((session_id.to_string(), cols, rows));
        Ok(())
    }

    fn kill(&self, session_id: &str) -> AppResult<()> {
        self.kill_with_reason(session_id, KillReason::Unknown)
    }

    fn kill_with_reason(&self, session_id: &str, reason: KillReason) -> AppResult<()> {
        self.kills.lock().unwrap().push(session_id.to_string());
        self.kill_reasons.lock().unwrap().push(reason);
        if let Some(error) = self.kill_error.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(())
    }

    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
        Ok(vec![SessionStatusInfo {
            session_id: "session-1".to_string(),
            status: SessionStatus::Idle,
            status_source: None,
            last_output_at: 100,
            pid: Some(42),
            exit_code: None,
            current_tool_name: None,
            current_tool_use_id: None,
            current_tool_summary: None,
            updated_at: 120,
            osc_progress: None,
            resource_policy: None,
            job_memory_warning: None,
            runtime_kind: None,
            wsl_distro: None,
            heavy_queue: None,
        }])
    }

    fn get_session_status(&self, session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
        Ok(self
            .get_all_status()?
            .into_iter()
            .find(|status| status.session_id == session_id))
    }

    fn get_session_output(&self, session_id: &str, lines: usize) -> AppResult<SessionOutput> {
        self.output_requests
            .lock()
            .unwrap()
            .push((session_id.to_string(), lines));
        Ok(SessionOutput {
            exited: None,
            retained: None,
            session_id: session_id.to_string(),
            lines: vec!["ready".to_string()],
        })
    }

    fn get_session_replay_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalReplaySnapshot>> {
        self.snapshot_requests
            .lock()
            .unwrap()
            .push(session_id.to_string());
        Ok(Some(TerminalReplaySnapshot {
            data: "\u{1b}[2J".to_string(),
            buffer_mode: TerminalBufferMode::Normal,
        }))
    }

    fn get_session_recovery_snapshot(
        &self,
        _session_id: &str,
    ) -> AppResult<Option<TerminalRecoverySnapshot>> {
        match self.recovery.lock().unwrap().clone() {
            Some(recovery) => Ok(recovery),
            None => Err(AppError::from("checkpoint not supported by this backend")),
        }
    }

    fn adopt_session(&self, session_id: &str) -> AppResult<bool> {
        self.adopted.lock().unwrap().push(session_id.to_string());
        Ok(true)
    }

    fn force_adopt_session(&self, session_id: &str) -> AppResult<bool> {
        self.force_adopted
            .lock()
            .unwrap()
            .push(session_id.to_string());
        Ok(true)
    }

    fn release_session(&self, session_id: &str) -> AppResult<()> {
        self.releases.lock().unwrap().push(session_id.to_string());
        Ok(())
    }

    fn claims_supported(&self) -> bool {
        self.claims_supported
    }

    fn session_provenance(
        &self,
        _session_id: &str,
    ) -> AppResult<Option<cc_panes_core::models::TerminalSessionProvenance>> {
        Ok(self.provenance.lock().unwrap().clone())
    }

    fn adoption_snapshot(&self) -> AppResult<TerminalAdoptionSnapshot> {
        if let Some(error) = self.adoption_snapshot_error.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(TerminalAdoptionSnapshot {
            claims_supported: self.claims_supported,
            daemon_generation: Some(100),
            owner_instance_id: self.adoption_owner.lock().unwrap().clone(),
            captured_at_ms: 200,
            complete: true,
            sessions: self.get_all_status()?,
            claims: std::collections::HashMap::new(),
            provenance: std::collections::HashMap::new(),
        })
    }
}

fn test_state(backend: Arc<MockTerminalBackend>) -> AppState {
    test_state_and_db(backend).0
}

fn test_state_and_db(
    backend: Arc<MockTerminalBackend>,
) -> (AppState, Arc<cc_panes_core::repository::Database>) {
    fn test_dir(name: &str) -> String {
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_millis();
        let path = std::env::temp_dir().join(format!("cc-panes-web-terminal-{name}-{millis}"));
        std::fs::create_dir_all(&path).expect("create temp dir");
        path.to_string_lossy().to_string()
    }

    let app_paths = Arc::new(AppPaths::new(Some(test_dir("terminal-state"))));
    let database = Arc::new(cc_panes_core::repository::Database::new_fallback().expect("db"));
    let project_repo = Arc::new(cc_panes_core::repository::ProjectRepository::new(
        database.clone(),
    ));
    let todo_repo = Arc::new(cc_panes_core::repository::TodoRepository::new(
        database.clone(),
    ));
    let spec_repo = Arc::new(cc_panes_core::repository::SpecRepository::new(
        database.clone(),
    ));
    let task_binding_repo = Arc::new(cc_panes_core::repository::TaskBindingRepository::new(
        database.clone(),
    ));
    let history_repo = Arc::new(cc_panes_core::repository::HistoryRepository::new(
        database.clone(),
    ));
    let runner_repo = Arc::new(cc_panes_core::repository::RunnerRepository::new(
        database.clone(),
    ));
    let usage_stats_repo = Arc::new(cc_panes_core::repository::UsageStatsRepository::new(
        database.clone(),
    ));
    let todo_service = Arc::new(TodoService::new(todo_repo));
    let process_monitor_service = Arc::new(ProcessMonitorService::new());
    let launch_history_service = Arc::new(LaunchHistoryService::new(history_repo));
    let launch_profile_service = Arc::new(
        cc_panes_core::services::LaunchProfileService::new_with_external_skill_registry(
            app_paths.launch_profiles_path(),
            Arc::new(cc_panes_core::services::ExternalSkillRegistry::new(
                Arc::new(cc_cli_adapters::CliToolRegistry::new()),
            )),
        ),
    );
    let usage_stats_service = Arc::new(cc_panes_core::services::UsageStatsService::new(
        usage_stats_repo,
        launch_history_service.clone(),
    ));
    let memory_service =
        Arc::new(cc_panes_core::services::MemoryService::new_memory().expect("memory"));
    let ssh_machine_service = Arc::new(SshMachineService::new(
        app_paths.data_dir().join("ssh-machines.json"),
        Arc::new(SshCredentialService::new_memory()),
    ));
    let state = AppState {
        terminal_backend: backend,
        workspace_service: Arc::new(WorkspaceService::new(app_paths.workspaces_dir())),
        project_service: Arc::new(ProjectService::new(project_repo)),
        provider_service: Arc::new(ProviderService::new(app_paths.providers_path())),
        settings_service: Arc::new(SettingsService::new_with_config_path(
            app_paths.data_dir().join("config.toml"),
        )),
        filesystem_service: Arc::new(FileSystemService::new()),
        todo_service: todo_service.clone(),
        spec_service: Arc::new(SpecService::new(spec_repo, todo_service)),
        task_verification_service: Arc::new(cc_panes_core::services::TaskVerificationService::new(
            app_paths.data_dir().to_path_buf(),
            Arc::new(TaskBindingService::new(task_binding_repo.clone())),
        )),
        fork_review_service: Arc::new(cc_panes_core::services::ForkReviewService::new(
            app_paths.data_dir().to_path_buf(),
        )),
        task_binding_service: Arc::new(TaskBindingService::new(task_binding_repo)),
        launch_history_service,
        layout_snapshot_service: Arc::new(LayoutSnapshotService::new(database.clone())),
        launch_profile_service,
        tab_schedule_service: crate::state::test_tab_schedule_service(),
        quick_command_service: Arc::new(cc_panes_core::services::QuickCommandService::new(
            app_paths.quick_commands_path(),
        )),
        memory_service,
        ssh_machine_service,
        session_restore_service: Arc::new(SessionRestoreService::new(
            database.clone(),
            app_paths.clone(),
        )),
        history_service: Arc::new(HistoryService::new()),
        worktree_service: Arc::new(WorktreeService::new()),
        runner_service: Arc::new(RunnerService::new(
            runner_repo,
            process_monitor_service.clone(),
        )),
        process_monitor_service,
        project_cli_hooks_service: Arc::new(cc_panes_core::services::ProjectCliHooksService::new(
            Arc::new(cc_cli_adapters::CliToolRegistry::new()),
        )),
        journal_service: Arc::new(cc_panes_core::services::JournalService::new(
            app_paths.workspaces_dir(),
        )),
        cli_registry: Arc::new(cc_cli_adapters::CliToolRegistry::new()),
        mcp_config_service: Arc::new(McpConfigService::new()),
        shared_mcp_service: Arc::new(SharedMcpService::new(&app_paths)),
        skill_service: Arc::new(cc_panes_core::services::SkillService::new()),
        plan_service: Arc::new(PlanService::new(
            app_paths.clone(),
            Arc::new(WorkspaceService::new(app_paths.workspaces_dir())),
        )),
        external_skill_registry: Arc::new(cc_panes_core::services::ExternalSkillRegistry::new(
            Arc::new(cc_cli_adapters::CliToolRegistry::new()),
        )),
        user_skill_service: Arc::new(cc_panes_core::services::UserSkillService::new(
            app_paths.user_skills_dir(),
        )),
        skill_library_service: Arc::new(cc_panes_core::services::SkillLibraryService::new(
            &app_paths, None,
        )),
        usage_stats_service,
        session_index_service: crate::state::test_session_index_service(app_paths.workspaces_dir()),
        ws_emitter: Arc::new(WsEmitter::new()),
        web_auth: Arc::new(crate::web_auth::WebAuthStore::default()),
        default_cwd: "/default/project".to_string(),
        output_mode: crate::state::TerminalOutputMode::Emitter,
        acp_host: std::sync::Arc::new(crate::routes::acp::AcpHost::unavailable()),
        db_access: Default::default(),
        data_db_guard: Default::default(),
    };
    (state, database)
}

#[tokio::test]
async fn create_session_maps_web_request_to_core_backend() {
    let backend = Arc::new(MockTerminalBackend::default());
    let state = test_state(backend.clone());

    let request = CreateSessionRequest {
        core: PartialCreateSessionRequest {
            project_path: Some("/repo".to_string()),
            cols: Some(100),
            rows: Some(40),
            cli_tool: CliTool::Codex,
            provider_id: Some("provider-1".to_string()),
            provider_selection: LaunchProviderSelection::Explicit,
            skip_mcp: true,
            initial_prompt: Some("inspect".to_string()),
            ..Default::default()
        },
        cwd: None,
        force_new: false,
    };

    let (status, Json(response)) = create_session(State(state), Json(request))
        .await
        .expect("create session");

    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(response.session_id, "created-session");
    let created = backend.created.lock().unwrap();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].project_path, "/repo");
    assert_eq!(created[0].cols, 100);
    assert_eq!(created[0].rows, 40);
    assert_eq!(created[0].cli_tool, CliTool::Codex);
    assert_eq!(created[0].provider_id.as_deref(), Some("provider-1"));
    assert_eq!(
        created[0].provider_selection,
        LaunchProviderSelection::Explicit
    );
    assert!(created[0].skip_mcp);
    assert_eq!(created[0].initial_prompt.as_deref(), Some("inspect"));
    assert!(created[0].extra_mcp_servers.is_empty());
}

#[tokio::test]
async fn create_session_passes_extra_mcp_servers_to_core_backend() {
    let backend = Arc::new(MockTerminalBackend::default());
    let state = test_state(backend.clone());

    // 走真实的 JSON 线格式（camelCase `extraMcpServers`），与 Mac 端 device client 发的一致。
    let request: CreateSessionRequest = serde_json::from_value(serde_json::json!({
        "projectPath": "/repo",
        "cliTool": "claude",
        "extraMcpServers": [{
            "name": "ccpanes-mac",
            "url": "http://192.168.1.2:4000/mcp",
            "headers": { "Authorization": "Bearer mac-token" }
        }]
    }))
    .expect("parse web request");

    let (status, _) = create_session(State(state), Json(request))
        .await
        .expect("create session");

    assert_eq!(status, StatusCode::CREATED);
    let created = backend.created.lock().unwrap();
    assert_eq!(created.len(), 1);
    let extra = &created[0].extra_mcp_servers;
    assert_eq!(extra.len(), 1);
    assert_eq!(extra[0].name, "ccpanes-mac");
    assert_eq!(extra[0].url, "http://192.168.1.2:4000/mcp");
    assert_eq!(
        extra[0].headers.get("Authorization").map(String::as_str),
        Some("Bearer mac-token")
    );
}

#[tokio::test]
async fn create_session_binds_resolved_model_to_launch_history() {
    let backend = Arc::new(MockTerminalBackend::default());
    *backend.resolved_model_id.lock().unwrap() = Some("provider-default".to_string());
    *backend.resolved_account_id.lock().unwrap() = Some("work".to_string());
    *backend.resolved_provider_id.lock().unwrap() = Some("provider-a".to_string());
    let state = test_state(backend);
    state
        .launch_history_service
        .add(
            "launch-model",
            "Project",
            "/repo",
            "claude",
            "local",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("seed launch history");

    let request = CreateSessionRequest {
        core: PartialCreateSessionRequest {
            launch_cwd: None,
            launch_id: Some("launch-model".to_string()),
            project_path: Some("/repo".to_string()),
            cli_tool: CliTool::Claude,
            // 供应商是继承来的：请求里没点名
            provider_id: None,
            ..Default::default()
        },
        cwd: None,
        force_new: false,
    };

    let (_, Json(response)) = create_session(State(state.clone()), Json(request))
        .await
        .expect("create session");
    assert_eq!(response.resolved_account_id.as_deref(), Some("work"));
    assert_eq!(response.resolved_provider_id.as_deref(), Some("provider-a"));

    let record = state
        .launch_history_service
        .find_by_launch_id("launch-model")
        .expect("find launch history")
        .expect("launch history row");
    assert_eq!(record.pty_session_id.as_deref(), Some("created-session"));
    assert_eq!(record.model_id.as_deref(), Some("provider-default"));
    // 请求没点名账号，历史里记的是后端解析出的那个
    assert_eq!(record.provider_account_id.as_deref(), Some("work"));
    // 供应商同理：记的是解析后实际用的那一家，不是请求里的空值
    assert_eq!(record.provider_id.as_deref(), Some("provider-a"));
}

fn restore_test_provenance() -> cc_panes_core::models::TerminalSessionProvenance {
    cc_panes_core::models::TerminalSessionProvenance {
        session_id: "session-1".to_string(),
        daemon_generation: 42,
        birth_nonce: "birth-1".to_string(),
        origin_instance_id: Some("instance-old".to_string()),
        origin_layout_id: Some("layout-origin".to_string()),
        origin_tab_id: Some("tab-origin".to_string()),
        origin_terminal_pane_id: Some("leaf-origin".to_string()),
        project_path: "/repo".to_string(),
        runtime_kind: "local".to_string(),
        cli_tool: "codex".to_string(),
        resume_id: Some("resume-1".to_string()),
        created_at_ms: 1,
    }
}

fn reused_session_request() -> CreateSessionRequest {
    CreateSessionRequest {
        core: PartialCreateSessionRequest {
            project_path: Some("/repo".to_string()),
            cols: Some(80),
            rows: Some(24),
            cli_tool: CliTool::Codex,
            resume_id: Some("resume-1".to_string()),
            origin_layout_id: Some("layout-current".to_string()),
            origin_tab_id: Some("tab-current".to_string()),
            origin_terminal_pane_id: Some("leaf-current".to_string()),
            expected_saved_session_id: Some("session-1".to_string()),
            ..Default::default()
        },
        cwd: None,
        force_new: false,
    }
}

#[tokio::test]
async fn reused_session_keeps_existing_layout_observation() {
    let provenance = restore_test_provenance();
    let backend = Arc::new(MockTerminalBackend {
        created_session_id: Mutex::new(Some("session-1".to_string())),
        claims_supported: true,
        provenance: Mutex::new(Some(provenance.clone())),
        ..Default::default()
    });
    let state = test_state(backend.clone());
    let original_request: CoreCreateSessionRequest = serde_json::from_value(json!({
        "projectPath": "/repo",
        "cols": 80,
        "rows": 24,
        "cliTool": "codex",
        "resumeId": "resume-1"
    }))
    .expect("original request");
    let original =
        SavedSession::from_creation(&original_request, &provenance).expect("original observation");
    state
        .session_restore_service
        .save_initial_observation(&original)
        .expect("save original observation");

    let (_, Json(response)) = create_session(State(state.clone()), Json(reused_session_request()))
        .await
        .expect("reuse session");

    assert_eq!(response.session_id, "session-1");
    let saved = state
        .session_restore_service
        .load_sessions()
        .expect("load sessions")
        .into_iter()
        .find(|session| session.session_id == "session-1")
        .expect("saved session");
    assert_eq!(saved.layout_id.as_deref(), Some("layout-origin"));
    assert_eq!(saved.tab_id, "tab-origin");
    assert_eq!(saved.terminal_pane_id.as_deref(), Some("leaf-origin"));
    assert!(backend.kills.lock().unwrap().is_empty());
    assert!(backend.releases.lock().unwrap().is_empty());
}

#[tokio::test]
async fn reused_session_persistence_failure_releases_without_killing_pty() {
    let backend = Arc::new(MockTerminalBackend {
        created_session_id: Mutex::new(Some("session-1".to_string())),
        claims_supported: true,
        provenance: Mutex::new(Some(restore_test_provenance())),
        ..Default::default()
    });
    let (state, database) = test_state_and_db(backend.clone());
    database
        .connection()
        .expect("database connection")
        .execute_batch("DROP TABLE terminal_session_provenance")
        .expect("drop provenance table");

    let error = match create_session(State(state), Json(reused_session_request())).await {
        Ok(_) => panic!("persistence failure must be returned"),
        Err(error) => error,
    };

    assert_eq!(error.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        backend.releases.lock().unwrap().as_slice(),
        &["session-1".to_string()]
    );
    assert!(backend.kills.lock().unwrap().is_empty());
}

/// 未知 CLI id 经 flatten 进来的实时启动请求也必须报错，不能回落到 Claude
/// （旧 daemon 收到新 UI 的新 CLI 时的场景）；老客户端只发 launchClaude 仍然可用。
#[test]
fn create_session_request_rejects_unknown_cli_tool() {
    let error = serde_json::from_value::<super::CreateSessionRequest>(serde_json::json!({
        "projectPath": "/tmp/project",
        "launchClaude": true,
        "cliTool": "some-future-cli",
    }))
    .err()
    .expect("unknown cliTool must be rejected")
    .to_string();
    assert!(
        error.contains("unknown CLI tool 'some-future-cli'"),
        "{error}"
    );

    let legacy = serde_json::from_value::<super::CreateSessionRequest>(serde_json::json!({
        "projectPath": "/tmp/project",
        "launchClaude": true,
    }))
    .expect("legacy launchClaude request");
    assert_eq!(legacy.core.cli_tool, super::CliTool::None);
    assert!(legacy.core.launch_claude);
}

#[tokio::test]
async fn create_session_accepts_prompt_alias_and_cwd_fallback() {
    let backend = Arc::new(MockTerminalBackend::default());
    let state = test_state(backend.clone());
    let request: CreateSessionRequest = serde_json::from_value(json!({
        "cwd": "/legacy/cwd",
        "prompt": "run this",
        "cols": 88,
        "rows": 22
    }))
    .expect("deserialize request");

    let _response = create_session(State(state), Json(request))
        .await
        .expect("create session");

    let created = backend.created.lock().unwrap();
    assert_eq!(created[0].project_path, "/legacy/cwd");
    assert_eq!(created[0].cols, 88);
    assert_eq!(created[0].rows, 22);
    assert_eq!(created[0].initial_prompt.as_deref(), Some("run this"));
}

#[tokio::test]
async fn create_session_preserves_backend_error_details() {
    let backend = Arc::new(MockTerminalBackend::default());
    *backend.create_error.lock().unwrap() = Some(AppError::coded_with_params(
        "PATH_NOT_FOUND",
        "Launch directory does not exist: /missing/repo",
        std::collections::HashMap::from([("path".to_string(), "/missing/repo".to_string())]),
    ));
    let state = test_state(backend);
    let request = CreateSessionRequest {
        core: PartialCreateSessionRequest {
            project_path: Some("/missing/repo".to_string()),
            ..Default::default()
        },
        cwd: None,
        force_new: false,
    };

    let error = match create_session(State(state), Json(request)).await {
        Ok(_) => panic!("backend launch error must be returned"),
        Err(error) => error,
    };

    assert_eq!(error.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(error.1.contains("PATH_NOT_FOUND"));
    assert!(error.1.contains("/missing/repo"));
}

fn local() -> Option<Extension<RequestOrigin>> {
    Some(Extension(RequestOrigin::Local))
}

fn force_body() -> Bytes {
    Bytes::from_static(br#"{"force":true}"#)
}

#[tokio::test]
async fn adopt_session_routes_force_body_to_force_adopt() {
    let backend = Arc::new(MockTerminalBackend::default());
    let state = test_state(backend.clone());

    let granted = adopt_session(
        State(state.clone()),
        Path("session-1".to_string()),
        local(),
        force_body(),
    )
    .await
    .expect("force adopt");
    assert!(granted.0);
    assert_eq!(
        backend.force_adopted.lock().unwrap().as_slice(),
        &["session-1".to_string()]
    );
    assert!(backend.adopted.lock().unwrap().is_empty());

    // 缺省 body / `{}` / 纯空白仍走普通认领
    for (id, body) in [
        ("session-2", Bytes::new()),
        ("session-3", Bytes::from_static(b"{}")),
        ("session-4", Bytes::from_static(b" \n")),
    ] {
        let normal = adopt_session(State(state.clone()), Path(id.to_string()), None, body)
            .await
            .expect("normal adopt");
        assert!(normal.0);
    }
    assert_eq!(
        backend.adopted.lock().unwrap().as_slice(),
        &["session-2", "session-3", "session-4"].map(str::to_string)
    );
}

#[tokio::test]
async fn adopt_session_rejects_malformed_body() {
    let backend = Arc::new(MockTerminalBackend::default());
    let state = test_state(backend.clone());
    let error = adopt_session(
        State(state),
        Path("session-1".to_string()),
        local(),
        Bytes::from_static(b"{not json"),
    )
    .await
    .expect_err("malformed body");
    assert_eq!(error.0, StatusCode::BAD_REQUEST);
    assert!(backend.adopted.lock().unwrap().is_empty());
}

#[tokio::test]
async fn remote_force_adopt_is_denied_unless_enabled() {
    let backend = Arc::new(MockTerminalBackend::default());
    let state = test_state(backend.clone());

    // 远程来源 / 缺失来源标记：默认拒绝，且不触达后端。
    for origin in [Some(Extension(RequestOrigin::Remote)), None] {
        let error = adopt_session(
            State(state.clone()),
            Path("session-1".to_string()),
            origin,
            force_body(),
        )
        .await
        .expect_err("remote force must be denied by default");
        assert_eq!(error.0, StatusCode::FORBIDDEN);
        assert!(error.1.contains(FORCE_ADOPT_REMOTE_DENIED));
    }
    assert!(backend.force_adopted.lock().unwrap().is_empty());

    // 远程的普通认领不受影响。
    let normal = adopt_session(
        State(state.clone()),
        Path("session-2".to_string()),
        Some(Extension(RequestOrigin::Remote)),
        Bytes::new(),
    )
    .await
    .expect("remote normal adopt");
    assert!(normal.0);

    // 开启「允许远程强制抢占」后放行。
    let mut settings = state.settings_service.get_settings();
    assert!(!settings.web_access.allow_remote_force_adopt);
    settings.web_access.allow_remote_force_adopt = true;
    state
        .settings_service
        .update_settings(settings)
        .expect("enable remote force adopt");
    let granted = adopt_session(
        State(state),
        Path("session-3".to_string()),
        Some(Extension(RequestOrigin::Remote)),
        force_body(),
    )
    .await
    .expect("remote force allowed when enabled");
    assert!(granted.0);
    assert_eq!(
        backend.force_adopted.lock().unwrap().as_slice(),
        &["session-3".to_string()]
    );
}

#[tokio::test]
async fn adopt_route_accepts_empty_body_without_content_type() {
    use axum::{body::Body, http::Request, routing::post, Router};
    use tower::ServiceExt;

    let backend = Arc::new(MockTerminalBackend::default());
    let app = Router::new()
        .route("/adopt/{id}", post(adopt_session))
        .with_state(test_state(backend.clone()));
    let response = app
        .oneshot(
            Request::post("/adopt/session-1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        backend.adopted.lock().unwrap().as_slice(),
        &["session-1".to_string()]
    );
}

#[test]
fn force_claim_unsupported_maps_to_not_implemented() {
    let error =
        terminal_operation_error(AppError::coded(FORCE_CLAIM_UNSUPPORTED, "daemon too old"));
    assert_eq!(error.0, StatusCode::NOT_IMPLEMENTED);
    assert!(error.1.contains(FORCE_CLAIM_UNSUPPORTED));
}

#[test]
fn refused_paste_maps_to_conflict_and_keeps_its_code() {
    for code in ["TERMINAL_AWAITING_ANSWER", "TERMINAL_INPUT_NOT_READY"] {
        let error = terminal_operation_error(AppError::coded(code, "refused"));
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert!(error.1.contains(code));
    }
}

#[tokio::test]
async fn adopt_session_releases_claim_when_snapshot_fails() {
    let backend = Arc::new(MockTerminalBackend {
        claims_supported: true,
        adoption_snapshot_error: Mutex::new(Some(AppError::from("snapshot failed"))),
        ..Default::default()
    });
    let state = test_state(backend.clone());

    let error = adopt_session(
        State(state),
        Path("session-1".to_string()),
        None,
        Bytes::new(),
    )
    .await
    .expect_err("snapshot error must be returned");

    assert_eq!(error.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(error.1.contains("snapshot failed"));
    assert_eq!(
        backend.releases.lock().unwrap().as_slice(),
        &["session-1".to_string()]
    );
}

#[tokio::test]
async fn adopt_session_releases_claim_when_observation_transfer_fails() {
    let backend = Arc::new(MockTerminalBackend {
        claims_supported: true,
        adoption_owner: Mutex::new(Some("owner-1".to_string())),
        ..Default::default()
    });
    let (state, database) = test_state_and_db(backend.clone());
    database
        .connection()
        .expect("database connection")
        .execute_batch("DROP TABLE terminal_sessions")
        .expect("drop terminal sessions table");

    let error = adopt_session(
        State(state),
        Path("session-1".to_string()),
        None,
        Bytes::new(),
    )
    .await
    .expect_err("observation transfer error must be returned");

    assert_eq!(error.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(error
        .1
        .contains("Failed to transfer terminal observation owner"));
    assert_eq!(
        backend.releases.lock().unwrap().as_slice(),
        &["session-1".to_string()]
    );
}

#[tokio::test]
async fn kill_route_only_forwards_paired_ui_reasons_and_respects_lease_conflicts() {
    use axum::{body::Body, http::Request, routing::delete, Router};
    use tower::ServiceExt;

    let backend = Arc::new(MockTerminalBackend::default());
    let app = Router::new()
        .route("/api/sessions/{id}", delete(kill_session))
        .with_state(test_state(backend.clone()));
    for (paired, query, expected) in [
        (true, "?reason=user-close", KillReason::UserClose),
        (true, "?reason=relaunch", KillReason::Relaunch),
        (true, "?reason=orphan-reclaim", KillReason::OrphanReclaim),
        (true, "?reason=mcp", KillReason::Unknown),
        (true, "?reason=daemon-reaper", KillReason::Unknown),
        (true, "?reason=launch-timeout", KillReason::Unknown),
        (true, "?reason=future", KillReason::Unknown),
        (true, "", KillReason::Unknown),
        (false, "?reason=relaunch", KillReason::Unknown),
    ] {
        let mut request = Request::delete(format!("/api/sessions/session-1{query}"));
        if paired {
            request = request.extension(DeviceTokenAuth("fixture".into()));
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(backend.kill_reasons.lock().unwrap().pop(), Some(expected));
    }
    *backend.kill_error.lock().unwrap() = Some(AppError::coded("SESSION_CLAIMED", "busy"));
    let response = app
        .oneshot(
            Request::delete("/api/sessions/session-1?reason=relaunch")
                .extension(DeviceTokenAuth("fixture".into()))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        *backend.kill_reasons.lock().unwrap(),
        [KillReason::Relaunch]
    );
}

#[tokio::test]
async fn terminal_operation_handlers_delegate_to_backend() {
    let backend = Arc::new(MockTerminalBackend::default());
    let state = test_state(backend.clone());

    assert_eq!(
        write_session(
            State(state.clone()),
            Path("session-1".to_string()),
            Json(WriteRequest {
                data: "abc".to_string(),
                // 缺省 = 用户输入，走普通 write 而非受回显判定的 write_reply。
                source: None,
            }),
        )
        .await
        .expect("write"),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        submit_session(
            State(state.clone()),
            Path("session-1".to_string()),
            Json(SubmitRequest {
                text: "hello".to_string(),
            }),
        )
        .await
        .expect("submit"),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        resize_session(
            State(state.clone()),
            Path("session-1".to_string()),
            Json(ResizeRequest {
                cols: 120,
                rows: 30
            }),
        )
        .await
        .expect("resize"),
        StatusCode::NO_CONTENT
    );
    let Json(status) = get_session_status(State(state.clone()), Path("session-1".to_string()))
        .await
        .expect("status");
    let Json(output) = get_session_output(
        State(state.clone()),
        Path("session-1".to_string()),
        Query(OutputQuery { lines: Some(10) }),
    )
    .await
    .expect("output");
    let Json(snapshot) = get_session_snapshot(State(state.clone()), Path("session-1".to_string()))
        .await
        .expect("snapshot");
    assert_eq!(
        kill_session(
            State(state),
            Path("session-1".to_string()),
            None,
            Query(KillQuery { reason: None })
        )
        .await
        .expect("kill"),
        StatusCode::NO_CONTENT
    );

    assert_eq!(status.status, SessionStatus::Idle);
    assert_eq!(output.lines, vec!["ready".to_string()]);
    assert!(snapshot.is_some());
    assert_eq!(
        backend.writes.lock().unwrap().as_slice(),
        &[("session-1".to_string(), "abc".to_string())]
    );
    assert_eq!(
        backend.submits.lock().unwrap().as_slice(),
        &[("session-1".to_string(), "hello".to_string())]
    );
    assert_eq!(
        backend.resizes.lock().unwrap().as_slice(),
        &[("session-1".to_string(), 120, 30)]
    );
    assert_eq!(
        backend.output_requests.lock().unwrap().as_slice(),
        &[("session-1".to_string(), 10)]
    );
    assert_eq!(
        backend.snapshot_requests.lock().unwrap().as_slice(),
        &["session-1".to_string()]
    );
    assert_eq!(
        backend.kills.lock().unwrap().as_slice(),
        &["session-1".to_string()]
    );
}

#[tokio::test]
async fn create_session_rejects_combined_ssh_and_wsl_launch() {
    let backend = Arc::new(MockTerminalBackend::default());
    let state = test_state(backend);
    let request = CreateSessionRequest {
        core: PartialCreateSessionRequest {
            ssh: Some(SshConnectionInfo {
                host: "example.com".to_string(),
                port: 22,
                user: Some("user".to_string()),
                auth_method: None,
                remote_path: "/repo".to_string(),
                identity_file: None,
                machine_id: None,
            }),
            wsl: Some(WslLaunchInfo {
                remote_path: "/repo".to_string(),
                workspace_remote_path: None,
                distro: None,
            }),
            ..Default::default()
        },
        cwd: None,
        force_new: false,
    };

    let error = match create_session(State(state), Json(request)).await {
        Ok(_) => panic!("combined launch should fail"),
        Err(error) => error,
    };

    assert_eq!(error.0, StatusCode::BAD_REQUEST);
}

#[test]
fn late_cleanup_releases_reused_session_and_kills_fresh_session() {
    let reused_backend = MockTerminalBackend::default();
    cleanup_late_session(
        &reused_backend,
        CreateSessionOutcome {
            session_id: "reused".to_string(),
            reused_existing: true,
            resolved_model_id: None,
            resolved_account_id: None,
            resolved_provider_id: None,
            issued_resume_id: None,
            launch_warnings: Vec::new(),
        },
    )
    .expect("release reused session");
    assert_eq!(
        reused_backend.releases.lock().unwrap().as_slice(),
        &["reused"]
    );
    assert!(reused_backend.kills.lock().unwrap().is_empty());

    let fresh_backend = MockTerminalBackend::default();
    cleanup_late_session(
        &fresh_backend,
        CreateSessionOutcome {
            session_id: "fresh".to_string(),
            reused_existing: false,
            resolved_model_id: None,
            resolved_account_id: None,
            resolved_provider_id: None,
            issued_resume_id: None,
            launch_warnings: Vec::new(),
        },
    )
    .expect("kill fresh session");
    assert_eq!(fresh_backend.kills.lock().unwrap().as_slice(), &["fresh"]);
    assert!(fresh_backend.releases.lock().unwrap().is_empty());
}
#[tokio::test]
async fn recovery_snapshot_serializes_end_seq_and_string_epochs() {
    let backend = Arc::new(MockTerminalBackend::default());
    *backend.recovery.lock().unwrap() = Some(Some(TerminalRecoverySnapshot {
        checkpoint: Some(cc_panes_core::models::TerminalCheckpoint {
            checkpoint_epoch: 117232978312953918,
            anchor_seq: 10,
            snapshot_ansi: "photo".to_string(),
            buffer_mode: TerminalBufferMode::Normal,
            cols: 80,
            rows: 24,
            checkpointed_at_ms: 1,
        }),
        delta: "tail".to_string(),
        buffer_mode: TerminalBufferMode::Normal,
        end_seq: 14,
        checkpoint_epoch: 117232978312953918,
        delta_geometry: None,
        delta_resizes: Vec::new(),
    }));
    let Json(dto) = get_session_recovery_snapshot(
        State(test_state(backend)),
        Path("session-1".to_string()),
        Query(RecoveryQuery::default()),
    )
    .await
    .expect("recovery");
    let wire = serde_json::to_value(dto).unwrap();
    assert_eq!(wire["endSeq"], 14);
    assert_eq!(wire["delta"], "tail");
    assert_eq!(wire["checkpointEpoch"], "117232978312953918");
    assert_eq!(wire["checkpoint"]["checkpointEpoch"], "117232978312953918");
    assert_eq!(wire["checkpoint"]["snapshotAnsi"], "photo");
}

#[tokio::test]
async fn recovery_snapshot_missing_session_is_structured_not_found() {
    let backend = Arc::new(MockTerminalBackend::default());
    *backend.recovery.lock().unwrap() = Some(None);
    let (status, Json(body)) = get_session_recovery_snapshot(
        State(test_state(backend)),
        Path("gone".to_string()),
        Query(RecoveryQuery::default()),
    )
    .await
    .expect_err("missing session");
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "NOT_FOUND");
}

#[tokio::test]
async fn recovery_snapshot_falls_back_to_legacy_replay_without_seq() {
    let backend = Arc::new(MockTerminalBackend::default());
    let Json(dto) = get_session_recovery_snapshot(
        State(test_state(backend.clone())),
        Path("session-1".to_string()),
        Query(RecoveryQuery::default()),
    )
    .await
    .expect("legacy fallback");
    let wire = serde_json::to_value(dto).unwrap();
    assert!(wire["checkpoint"].is_null());
    assert_eq!(wire["delta"], "\u{1b}[2J");
    assert_eq!(wire["endSeq"], 0);
    assert_eq!(wire["checkpointEpoch"], "0");
    assert_eq!(
        backend.snapshot_requests.lock().unwrap().as_slice(),
        &["session-1".to_string()]
    );
}

fn recovery_with(delta: &str, resizes: Vec<(u64, u16, u16)>) -> TerminalRecoverySnapshot {
    TerminalRecoverySnapshot {
        checkpoint: Some(cc_panes_core::models::TerminalCheckpoint {
            checkpoint_epoch: 1,
            anchor_seq: 0,
            snapshot_ansi: "photo".to_string(),
            buffer_mode: TerminalBufferMode::Normal,
            cols: 100,
            rows: 30,
            checkpointed_at_ms: 1,
        }),
        delta: delta.to_string(),
        buffer_mode: TerminalBufferMode::Normal,
        end_seq: 999,
        checkpoint_epoch: 1,
        delta_geometry: Some(TerminalGeometry {
            cols: 120,
            rows: 40,
        }),
        delta_resizes: resizes
            .into_iter()
            .map(
                |(offset, cols, rows)| cc_panes_core::models::TerminalDeltaResize {
                    offset,
                    cols,
                    rows,
                },
            )
            .collect(),
    }
}

#[test]
fn trim_keeps_short_delta_untouched() {
    let mut snap = recovery_with("line1\nline2\n", vec![]);
    trim_recovery_delta(&mut snap, 100);
    assert_eq!(snap.delta, "line1\nline2\n");
    assert!(snap.checkpoint.is_some());
}

#[test]
fn trim_cuts_at_line_boundary_drops_photo_and_shifts_resizes() {
    // "aaaa\n" 5 + "bbbb\n" 5 + "cc😀\n" 5 (emoji = 2 UTF-16) + "dddd\n" 5 = 20 units
    let delta = "aaaa\nbbbb\ncc😀\ndddd\n";
    let mut snap = recovery_with(delta, vec![(3, 90, 20), (12, 80, 24), (17, 70, 22)]);
    trim_recovery_delta(&mut snap, 12);
    // 需要丢 8 个码元 → 落在第二行中间，从第二行之后（第 10 个码元）开始
    assert_eq!(snap.delta, format!("{TRIM_PREFIX}cc😀\ndddd\n"));
    assert!(snap.checkpoint.is_none());
    assert_eq!(snap.end_seq, 999);
    // offset 3 在截断点之前 → 成为起点网格；12、17 平移 10 再加前缀长度
    assert_eq!(
        snap.delta_geometry,
        Some(TerminalGeometry { cols: 90, rows: 20 })
    );
    let prefix = TRIM_PREFIX.encode_utf16().count() as u64;
    let offsets: Vec<u64> = snap.delta_resizes.iter().map(|r| r.offset).collect();
    assert_eq!(offsets, vec![2 + prefix, 7 + prefix]);
    let tail: Vec<u16> = snap.delta.encode_utf16().collect();
    assert_eq!(
        String::from_utf16(&tail[(2 + prefix) as usize..]).unwrap(),
        "😀\ndddd\n"
    );
}

#[tokio::test]
async fn recovery_snapshot_honors_max_delta_query() {
    let backend = Arc::new(MockTerminalBackend::default());
    let long = "0123456789\n".repeat(1000);
    *backend.recovery.lock().unwrap() = Some(Some(recovery_with(&long, vec![])));
    let Json(dto) = get_session_recovery_snapshot(
        State(test_state(backend)),
        Path("session-1".to_string()),
        Query(RecoveryQuery {
            max_delta: Some(110),
            ..Default::default()
        }),
    )
    .await
    .expect("recovery");
    let wire = serde_json::to_value(dto).unwrap();
    let delta = wire["delta"].as_str().unwrap();
    assert!(delta.len() <= 110 + TRIM_PREFIX.len());
    assert!(wire["checkpoint"].is_null());
    assert_eq!(wire["endSeq"], 999);
}

#[test]
fn since_returns_only_the_increment_in_the_same_epoch() {
    // delta = 「ab😀\ncd\n」，UTF-8 共 10 字节，end_seq=999 → 起点 989
    let mut snap = recovery_with("ab😀\ncd\n", vec![(3, 90, 20), (6, 80, 24)]);
    let start = 999 - "ab😀\ncd\n".len() as u64;
    // since 落在 😀 之后（a b + 4 字节 emoji = 6 字节）
    assert!(apply_since(&mut snap, start + 6, 1, None));
    assert_eq!(snap.delta, "\ncd\n");
    assert!(snap.checkpoint.is_none());
    // 截断点 = 「ab😀」= 4 个 UTF-16 码元：offset 3 生效为起点网格，6 平移成 2
    assert_eq!(
        snap.delta_geometry,
        Some(TerminalGeometry { cols: 90, rows: 20 })
    );
    assert_eq!(
        snap.delta_resizes
            .iter()
            .map(|r| r.offset)
            .collect::<Vec<_>>(),
        vec![2]
    );
}

#[test]
fn since_rejects_other_epoch_out_of_window_mid_char_and_too_large() {
    let base = recovery_with("ab😀\ncd\n", vec![]);
    let start = 999 - base.delta.len() as u64;
    for (since, epoch, max) in [
        (start + 6, 2, None), // epoch 变了（会话重启 / 换 daemon）
        (start - 1, 1, None), // 已滑出保留窗口
        (1000, 1, None),      // 超过末尾
        (start + 3, 1, None), // 落在 emoji 中间
        (start, 1, Some(3)),  // 增量比 maxDelta 还大
    ] {
        let mut snap = base.clone();
        assert!(
            !apply_since(&mut snap, since, epoch, max),
            "since={since} epoch={epoch}"
        );
        assert_eq!(snap.delta, base.delta);
    }
}

#[tokio::test]
async fn recovery_snapshot_echoes_applied_since() {
    let backend = Arc::new(MockTerminalBackend::default());
    *backend.recovery.lock().unwrap() = Some(Some(recovery_with("hello\nworld\n", vec![])));
    let start = 999 - "hello\nworld\n".len() as u64;
    let Json(dto) = get_session_recovery_snapshot(
        State(test_state(backend)),
        Path("session-1".to_string()),
        Query(RecoveryQuery {
            max_delta: Some(1000),
            since_seq: Some(start + 6),
            epoch: Some("1".to_string()),
        }),
    )
    .await
    .expect("recovery");
    let wire = serde_json::to_value(dto).unwrap();
    assert_eq!(wire["delta"], "world\n");
    assert_eq!(wire["sinceSeq"], start + 6);
    assert_eq!(wire["endSeq"], 999);
}

fn seed_launch(state: &AppState, launch_id: &str) {
    state
        .launch_history_service
        .add(
            launch_id, "Project", "/repo", "claude", "local", None, None, None, None, None, None,
            None, None, None, None,
        )
        .expect("seed launch history");
}

#[tokio::test]
async fn session_list_carries_the_last_prompt_when_known() {
    let state = test_state(Arc::new(MockTerminalBackend::default()));
    let Json(rows) = list_sessions(State(state.clone())).await.expect("list");
    let wire = serde_json::to_value(&rows).unwrap();
    assert_eq!(wire[0]["sessionId"], "session-1");
    assert_eq!(wire[0]["status"], "idle");
    assert!(wire[0].get("lastPrompt").is_none(), "omitted when unknown");

    seed_launch(&state, "launch-1");
    let history = &state.launch_history_service;
    history
        .bind_pty_session("launch-1", "session-1", "claude", None, None, None)
        .expect("bind");
    history
        .update_last_prompt_by_pty_session_id("session-1", "修登录")
        .expect("store");
    let Json(rows) = list_sessions(State(state)).await.expect("list");
    let wire = serde_json::to_value(&rows).unwrap();
    assert_eq!(wire[0]["lastPrompt"], "修登录");
}

fn resume_request(launch_id: &str, force_new: bool) -> CreateSessionRequest {
    CreateSessionRequest {
        core: PartialCreateSessionRequest {
            launch_id: Some(launch_id.to_string()),
            project_path: Some("/repo".to_string()),
            cli_tool: CliTool::Claude,
            resume_id: Some("conv-1".to_string()),
            ..Default::default()
        },
        cwd: None,
        force_new,
    }
}

#[tokio::test]
async fn resume_reuses_tabless_live_pty_of_same_conversation() {
    let backend = Arc::new(MockTerminalBackend::default());
    let state = test_state(backend.clone());
    // 手机早先续接的那份：PTY session-1 还活着（mock 的 get_all_status 报它 idle），没有任何桌面标签
    seed_launch(&state, "ios-first");
    state
        .launch_history_service
        .bind_pty_session("ios-first", "session-1", "claude", None, None, None)
        .expect("bind");
    state
        .launch_history_service
        .update_resume_session_with_source_by_pty("session-1", "conv-1", "hook")
        .expect("resume id");
    // 手机这次照例先登记一条启动记录再建会话
    seed_launch(&state, "ios-second");

    let (status, Json(response)) = create_session(
        State(state.clone()),
        Json(resume_request("ios-second", false)),
    )
    .await
    .expect("create session");

    assert_eq!(status, StatusCode::OK);
    assert_eq!(response.session_id, "session-1");
    assert!(response.reused_existing);
    assert!(backend.created.lock().unwrap().is_empty());
    // 预登记、没绑上 PTY 的那条不留在启动历史里
    assert!(state
        .launch_history_service
        .find_by_launch_id("ios-second")
        .expect("query")
        .is_none());
    let wire = serde_json::to_value(&response).expect("json");
    assert_eq!(wire["reusedExisting"], true);
}

#[tokio::test]
async fn resume_force_new_still_spawns() {
    let backend = Arc::new(MockTerminalBackend::default());
    let state = test_state(backend.clone());
    seed_launch(&state, "first");
    state
        .launch_history_service
        .bind_pty_session("first", "session-1", "claude", None, None, None)
        .expect("bind");
    state
        .launch_history_service
        .update_resume_session_with_source_by_pty("session-1", "conv-1", "hook")
        .expect("resume id");
    seed_launch(&state, "second");

    let (status, Json(response)) =
        create_session(State(state), Json(resume_request("second", true)))
            .await
            .expect("create session");

    assert_eq!(status, StatusCode::CREATED);
    assert!(!response.reused_existing);
    assert_eq!(backend.created.lock().unwrap().len(), 1);
    assert!(serde_json::to_value(&response)
        .expect("json")
        .get("reusedExisting")
        .is_none());
}

#[tokio::test]
async fn back_to_back_resumes_of_one_conversation_spawn_once() {
    let backend = Arc::new(MockTerminalBackend::default());
    // 新建出来的就是 mock 状态列表里那个活会话
    *backend.created_session_id.lock().unwrap() = Some("session-1".to_string());
    let state = test_state(backend.clone());
    seed_launch(&state, "tap-1");
    seed_launch(&state, "tap-2");

    let first = create_session(State(state.clone()), Json(resume_request("tap-1", false)));
    let second = create_session(State(state.clone()), Json(resume_request("tap-2", false)));
    let (a, b) = tokio::join!(first, second);
    let (a, b) = (a.expect("first").1 .0, b.expect("second").1 .0);

    assert_eq!(backend.created.lock().unwrap().len(), 1);
    assert_eq!(a.session_id, "session-1");
    assert_eq!(b.session_id, "session-1");
    assert!(a.reused_existing ^ b.reused_existing);
    // 下发的 resume id 立刻记在启动记录上（不等 CLI hook）
    let record = state
        .launch_history_service
        .find_by_pty_session_id("session-1")
        .expect("query")
        .expect("row");
    assert_eq!(record.resume_session_id.as_deref(), Some("conv-1"));
}

#[tokio::test]
async fn live_by_resume_reports_tabless_pty() {
    let backend = Arc::new(MockTerminalBackend::default());
    let state = test_state(backend);
    seed_launch(&state, "ios-first");
    state
        .launch_history_service
        .bind_pty_session("ios-first", "session-1", "claude", None, None, None)
        .expect("bind");
    state
        .launch_history_service
        .update_resume_session_with_source_by_pty("session-1", "conv-1", "hook")
        .expect("resume id");

    let query = |cli: &str, resume: &str| LiveByResumeQuery {
        cli_tool: cli.to_string(),
        resume_id: resume.to_string(),
    };
    let Json(found) =
        live_session_by_resume(State(state.clone()), Query(query("claude", "conv-1")))
            .await
            .expect("lookup");
    assert_eq!(found.session_id.as_deref(), Some("session-1"));
    let Json(other_cli) =
        live_session_by_resume(State(state.clone()), Query(query("codex", "conv-1")))
            .await
            .expect("lookup");
    assert_eq!(other_cli.session_id, None);
    let Json(unknown) = live_session_by_resume(State(state), Query(query("claude", "nope")))
        .await
        .expect("lookup");
    assert_eq!(unknown.session_id, None);
}

/// docs/123 S2b（Codex S2 第二轮 #1、#2）：data.db 只读时，建会话和接管会话在碰后端
/// 之前就被写路由策略拒掉——不会先 spawn PTY / 拿 claim 再因为写不进库而回滚。
#[tokio::test]
async fn read_only_db_rejects_create_and_adopt_before_touching_the_backend() {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    async fn post(
        router: &axum::Router,
        uri: &str,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let response = router
            .clone()
            .oneshot(
                Request::post(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }

    let older = crate::db_open::fixtures::DesktopDb::older("terminal-read-only");
    let backend = Arc::new(MockTerminalBackend {
        claims_supported: true,
        ..Default::default()
    });
    *backend.adoption_owner.lock().unwrap() = Some("owner".to_string());
    let mut state = test_state(backend.clone());
    state.db_access = crate::db_open::open_web_database(
        &older.path,
        crate::db_open::EffectiveDbMode::Follower,
        cc_panes_core::repository::HostPlatform::default(),
    )
    .expect("open companion")
    .access;
    let router = crate::routes::build_router(state);

    let (status, body) = post(
        &router,
        "/api/sessions",
        json!({"projectPath": "/default/project", "cliTool": "none"}),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], crate::route_policy::DB_READ_ONLY_CODE);
    assert!(backend.created.lock().unwrap().is_empty(), "no PTY spawned");

    for force in [false, true] {
        let (status, body) = post(
            &router,
            "/api/sessions/session-1/adopt",
            json!({"force": force}),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(body["code"], crate::route_policy::DB_READ_ONLY_CODE);
    }
    assert!(backend.adopted.lock().unwrap().is_empty(), "no claim taken");
    assert!(
        backend.force_adopted.lock().unwrap().is_empty(),
        "no owner displaced"
    );
    assert!(backend.releases.lock().unwrap().is_empty());

    // 对照：库可写时同一个路由器配置确实能走到后端。
    let current = crate::db_open::fixtures::DesktopDb::new("terminal-writable");
    let mut state = test_state(backend.clone());
    state.db_access = crate::db_open::open_web_database(
        &current.path,
        crate::db_open::EffectiveDbMode::Follower,
        cc_panes_core::repository::HostPlatform::default(),
    )
    .expect("open companion")
    .access;
    let router = crate::routes::build_router(state);
    let (status, body) = post(
        &router,
        "/api/sessions/session-1/adopt",
        json!({"force": false}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(backend.adopted.lock().unwrap().as_slice(), ["session-1"]);
}

/// 桌面没开时没人听发号事件、也没人接 hook：手机新开的对话也要当场记下 id，
/// 之后续接才认得出它还活着。
#[tokio::test]
async fn fresh_launch_records_the_issued_id_and_resume_finds_it_alive() {
    let backend = Arc::new(MockTerminalBackend::default());
    *backend.created_session_id.lock().unwrap() = Some("session-1".to_string());
    *backend.issued_resume_id.lock().unwrap() = Some("conv-1".to_string());
    let state = test_state(backend.clone());
    seed_launch(&state, "ios-first");
    let mut fresh = resume_request("ios-first", false);
    fresh.core.resume_id = None;
    create_session(State(state.clone()), Json(fresh))
        .await
        .expect("fresh launch");
    let record = state
        .launch_history_service
        .find_by_pty_session_id("session-1")
        .expect("query")
        .expect("row");
    assert_eq!(record.resume_session_id.as_deref(), Some("conv-1"));

    let (_, Json(resumed)) = create_session(
        State(state.clone()),
        Json(resume_request("ios-second", false)),
    )
    .await
    .expect("resume");
    assert!(resumed.reused_existing);
    assert_eq!(backend.created.lock().unwrap().len(), 1);
}

/// 续接没带运行配置：沿用最近一次带配置的那份，中间没续上的空记录不算；点名了就听点名的。
#[tokio::test]
async fn resume_inherits_the_last_profile_of_the_conversation() {
    let backend = Arc::new(MockTerminalBackend::default());
    let state = test_state(backend.clone());
    let profile = state
        .launch_profile_service
        .create_profile(
            serde_json::from_value(serde_json::json!({ "name": "other launcher" })).expect("draft"),
        )
        .expect("profile")
        .id;
    let seed = |launch: &str, pty: &str, profile: Option<&str>| {
        let history = &state.launch_history_service;
        history
            .add(
                launch, "Project", "/repo", "claude", "local", None, None, None, None, None, None,
                None, None, profile, None,
            )
            .expect("seed");
        history
            .bind_pty_session(launch, pty, "claude", None, None, None)
            .expect("bind");
        history
            .update_resume_session_with_source_by_pty(pty, "conv-1", "issued")
            .expect("resume id");
    };
    seed("original", "gone-1", Some(&profile));
    seed("failed-resume", "gone-2", None);

    create_session(State(state.clone()), Json(resume_request("third", true)))
        .await
        .expect("resume");
    let mut named = resume_request("fourth", true);
    named.core.provider_id = Some("provider-a".to_string());
    let _ = create_session(State(state.clone()), Json(named)).await;

    let created = backend.created.lock().unwrap();
    assert_eq!(
        created[0].launch_profile_id.as_deref(),
        Some(profile.as_str())
    );
    assert_eq!(created[1].launch_profile_id, None);
}

/// 后端慢的时候 I/O 线程还能干别的（单线程运行时上最容易看出来）。
#[tokio::test(flavor = "current_thread")]
async fn a_slow_backend_does_not_block_the_io_thread() {
    let state = test_state(Arc::new(MockTerminalBackend::default()));
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let slow = with_backend(&state, move |_| {
        wait.recv_timeout(Duration::from_secs(10))
            .map_err(|error| AppError::from(error.to_string()))
    });
    // 占着线程的话，下面这句轮不到执行，上面就会超时出错。
    let (result, ()) = tokio::join!(slow, async { release.send(()).unwrap() });
    result.expect("the I/O thread was blocked by the backend call");
}

/// 启动记录里没有配置：按转录所在的数据目录，用同一客户端最近一次启动的那份。
#[tokio::test]
async fn resume_infers_the_profile_from_the_transcript_directory() {
    let backend = Arc::new(MockTerminalBackend::default());
    let (mut state, database) = test_state_and_db(backend.clone());
    let index = Arc::new(cc_panes_core::repository::SessionIndexRepository::new(
        database,
    ));
    state.session_index_service = Arc::new(cc_panes_core::services::SessionIndexService::new(
        index.clone(),
        state.launch_history_service.clone(),
        state.workspace_service.clone(),
    ));
    let profile = |name: &str| {
        state
            .launch_profile_service
            .create_profile(
                serde_json::from_value(serde_json::json!({ "name": name })).expect("draft"),
            )
            .expect("profile")
            .id
    };
    let (right, other) = (profile("right"), profile("other"));
    let seed = |conversation: &str, root: &str, profile: Option<&str>| {
        index
            .upsert_session(
                &serde_json::from_value(serde_json::json!({
                    "sessionId": conversation, "cliTool": "claude",
                    "filePath": format!("{root}/projects/-repo/{conversation}.jsonl"),
                    "cwd": "/repo", "projectPathNorm": "/repo", "projectName": "repo",
                    "workspaceName": null, "firstPrompt": "", "lastSummary": "",
                    "messageCount": 1, "mtimeMs": 1, "size": 1, "source": "local",
                    "wslDistro": null, "updatedAt": "2026-01-01T00:00:00Z"
                }))
                .expect("entry"),
            )
            .expect("index");
        let history = &state.launch_history_service;
        history
            .add(
                conversation,
                "Project",
                "/repo",
                "claude",
                "local",
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                profile,
                None,
            )
            .expect("launch");
        history
            .bind_pty_session(conversation, conversation, "claude", None, None, None)
            .expect("bind");
        history
            .update_resume_session_with_source_by_pty(conversation, conversation, "issued")
            .expect("resume id");
    };
    seed("same-client", "/one", Some(&right));
    seed("deleted-profile", "/one", Some("gone"));
    seed("other-client", "/two", Some(&other));
    seed("conv-1", "/one", None);

    let _ = create_session(State(state.clone()), Json(resume_request("next", true)))
        .await
        .expect("resume");
    assert_eq!(
        backend.created.lock().unwrap()[0]
            .launch_profile_id
            .as_deref(),
        Some(right.as_str())
    );
}
