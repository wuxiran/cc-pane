use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::{
    body::Body,
    extract::connect_info::ConnectInfo,
    http::{header, Request, StatusCode},
};
use cc_panes_core::{
    models::{settings::AppSettings, TerminalBufferMode},
    repository::{
        Database, HistoryRepository, ProjectRepository, RunnerRepository, SpecRepository,
        TaskBindingRepository, TodoRepository,
    },
    services::{
        terminal_service::{SessionOutput, SessionStatus},
        FileSystemService, HistoryService, LaunchHistoryService, LayoutSnapshotService,
        McpConfigService, PlanService, ProcessMonitorService, ProjectService, ProviderService,
        RunnerService, SessionRestoreService, SettingsService, SharedMcpService, SpecService,
        SshCredentialService, SshMachineService, TaskBindingService, TerminalBackend, TodoService,
        WorkspaceService, WorktreeService,
    },
    utils::{AppPaths, AppResult},
};
use tower::util::ServiceExt;

use crate::{state::TerminalOutputMode, web_auth::WebAuthStore, ws_emitter::WsEmitter};

#[derive(Default)]
struct NoopTerminalBackend {
    writes: std::sync::atomic::AtomicUsize,
    kills: std::sync::atomic::AtomicUsize,
    releases: std::sync::atomic::AtomicUsize,
}

impl TerminalBackend for NoopTerminalBackend {
    fn create_session(
        &self,
        _request: cc_panes_core::models::CreateSessionRequest,
    ) -> AppResult<String> {
        Ok("session".to_string())
    }

    fn write(&self, _session_id: &str, _data: &str) -> AppResult<()> {
        self.writes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    fn submit_text_to_session(&self, _session_id: &str, _text: &str) -> AppResult<()> {
        Ok(())
    }

    fn resize(&self, _session_id: &str, _cols: u16, _rows: u16) -> AppResult<()> {
        Ok(())
    }

    fn release_owned_sessions(&self) -> AppResult<()> {
        self.releases
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    fn kill(&self, _session_id: &str) -> AppResult<()> {
        self.kills.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    fn get_all_status(&self) -> AppResult<Vec<cc_panes_core::services::SessionStatusInfo>> {
        Ok(vec![cc_panes_core::services::SessionStatusInfo {
            session_id: "session".to_string(),
            status: SessionStatus::Idle,
            status_source: None,
            last_output_at: 0,
            pid: None,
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
        }])
    }

    fn get_session_status(
        &self,
        session_id: &str,
    ) -> AppResult<Option<cc_panes_core::services::SessionStatusInfo>> {
        Ok(self
            .get_all_status()?
            .into_iter()
            .find(|status| status.session_id == session_id))
    }

    fn get_session_output(&self, session_id: &str, _lines: usize) -> AppResult<SessionOutput> {
        Ok(SessionOutput {
            exited: None,
            retained: None,
            session_id: session_id.to_string(),
            lines: Vec::new(),
        })
    }

    fn get_session_replay_snapshot(
        &self,
        _session_id: &str,
    ) -> AppResult<Option<cc_panes_core::models::TerminalReplaySnapshot>> {
        Ok(Some(cc_panes_core::models::TerminalReplaySnapshot {
            data: String::new(),
            buffer_mode: TerminalBufferMode::Normal,
        }))
    }
}

fn test_dir(name: &str) -> std::path::PathBuf {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock")
        .as_millis();
    let path = std::env::temp_dir().join(format!("cc-panes-web-auth-{name}-{millis}"));
    std::fs::create_dir_all(&path).expect("create temp dir");
    path
}

fn test_state(name: &str) -> crate::state::AppState {
    let root = test_dir(name);
    let app_paths = Arc::new(AppPaths::new(Some(
        root.join("data").to_string_lossy().to_string(),
    )));
    let db = Arc::new(Database::new_fallback().expect("db"));
    let project_repo = Arc::new(ProjectRepository::new(db.clone()));
    let todo_repo = Arc::new(TodoRepository::new(db.clone()));
    let spec_repo = Arc::new(SpecRepository::new(db.clone()));
    let task_binding_repo = Arc::new(TaskBindingRepository::new(db.clone()));
    let history_repo = Arc::new(HistoryRepository::new(db.clone()));
    let runner_repo = Arc::new(RunnerRepository::new(db.clone()));
    let usage_stats_repo = Arc::new(cc_panes_core::repository::UsageStatsRepository::new(
        db.clone(),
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

    crate::state::AppState {
        terminal_backend: Arc::new(NoopTerminalBackend::default()),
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
        layout_snapshot_service: Arc::new(LayoutSnapshotService::new(db.clone())),
        launch_profile_service,
        tab_schedule_service: crate::state::test_tab_schedule_service(),
        quick_command_service: Arc::new(cc_panes_core::services::QuickCommandService::new(
            app_paths.quick_commands_path(),
        )),
        memory_service,
        ssh_machine_service,
        session_restore_service: Arc::new(SessionRestoreService::new(db, app_paths.clone())),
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
        web_auth: Arc::new(WebAuthStore::default()),
        default_cwd: root.to_string_lossy().to_string(),
        output_mode: TerminalOutputMode::Emitter,
        acp_host: std::sync::Arc::new(crate::routes::acp::AcpHost::unavailable()),
        db_access: Default::default(),
        data_db_guard: Default::default(),
    }
}

fn enable_auth(state: &crate::state::AppState) {
    let mut settings = state.settings_service.get_settings();
    settings.web_access.auth_enabled = true;
    settings.web_access.username = "operator".to_string();
    settings
        .web_access
        .set_password("secret")
        .expect("set web password");
    state
        .settings_service
        .update_settings(settings)
        .expect("update auth settings");
}

fn remote_settings() -> AppSettings {
    let mut settings = AppSettings::default();
    settings.web_access.allow_lan = true;
    settings.web_access.auth_enabled = true;
    settings.web_access.username = "operator".to_string();
    settings
        .web_access
        .set_password("secret")
        .expect("set web password");
    settings.web_access.ip_whitelist = vec!["192.168.1.10".to_string()];
    settings
}

async fn login_cookie(app: axum::Router) -> String {
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"username":"operator","password":"secret"}"#))
                .expect("login request"),
        )
        .await
        .expect("login response");

    assert_eq!(response.status(), StatusCode::OK);
    response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .expect("session cookie")
        .to_string()
}

#[tokio::test]
async fn default_web_api_does_not_require_login() {
    let state = test_state("default");
    let app = super::build_router(state);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/settings")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn auth_enabled_api_requires_login_cookie() {
    let state = test_state("requires-login");
    enable_auth(&state);
    let app = super::build_router(state);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/settings")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let cookie = login_cookie(app.clone()).await;
    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/settings")
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .expect("authenticated request"),
        )
        .await
        .expect("authenticated response");

    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn remote_read_only_blocks_write_unless_authenticated_write_enabled() {
    let state = test_state("read-only-authenticated-write");
    let mut settings = remote_settings();
    settings.web_access.ip_whitelist.clear();
    settings.web_access.remote_read_only = true;
    state
        .settings_service
        .update_settings(settings)
        .expect("enable read-only settings");
    let app = super::build_router(state.clone());
    let cookie = login_cookie(app.clone()).await;

    let write_request = |cookie: &str| {
        let mut request = Request::builder()
            .method("POST")
            .uri("/api/sessions/session/write")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, cookie)
            .header("x-forwarded-for", "100.64.0.5")
            .body(Body::from(r#"{"data":"ls"}"#))
            .expect("write request");
        request.extensions_mut().insert(ConnectInfo(SocketAddr::new(
            IpAddr::from([127, 0, 0, 1]),
            4545,
        )));
        request
    };

    // 开关关闭：已登录的远程会话写入仍被只读模式拒绝（回归保护）
    let response = app
        .clone()
        .oneshot(write_request(&cookie))
        .await
        .expect("read-only response");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    // 开关开启：已登录的远程会话恢复写权限
    let mut settings = state.settings_service.get_settings();
    settings.web_access.remote_authenticated_write = true;
    state
        .settings_service
        .update_settings(settings)
        .expect("enable authenticated write");
    let response = app
        .oneshot(write_request(&cookie))
        .await
        .expect("authenticated write response");
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn remote_api_respects_lan_gate_and_whitelist() {
    let state = test_state("remote");
    let app = super::build_router(state.clone());
    let mut request = Request::builder()
        .uri("/api/settings")
        .body(Body::empty())
        .expect("remote request");
    request.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        IpAddr::from([192, 168, 1, 10]),
        4545,
    )));

    let response = app.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    state
        .settings_service
        .update_settings(remote_settings())
        .expect("enable remote settings");
    let cookie = login_cookie(app.clone()).await;
    let mut request = Request::builder()
        .uri("/api/settings")
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("remote authenticated request");
    request.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        IpAddr::from([192, 168, 1, 10]),
        4545,
    )));

    let response = app.oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK);
}

#[path = "auth_security_tests.rs"]
mod security;

#[path = "device_auth_tests.rs"]
mod device_auth;

#[path = "provider_export_tests.rs"]
mod provider_export;

#[path = "web_sessions_tests.rs"]
mod web_sessions;

#[path = "acp_tests.rs"]
mod acp;

#[path = "acp_handoff_tests.rs"]
mod acp_handoff;

async fn login_status(app: axum::Router, password: &str) -> StatusCode {
    app.oneshot(
        Request::builder()
            .method("POST")
            .uri("/api/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(format!(
                r#"{{"username":"operator","password":"{password}"}}"#
            )))
            .expect("login request"),
    )
    .await
    .expect("login response")
    .status()
}

#[tokio::test]
async fn password_changed_on_disk_applies_without_restart_and_revokes_sessions() {
    let state = test_state("password-rotation");
    enable_auth(&state);
    let config_path = state.settings_service.config_path().to_path_buf();
    let app = super::build_router(state);
    let old_cookie = login_cookie(app.clone()).await;

    // 桌面端是另一个进程：用独立的 SettingsService 直接改磁盘上的密码。
    let desktop = SettingsService::new_with_config_path(config_path);
    let mut settings = desktop.get_settings();
    settings
        .web_access
        .set_password("rotated")
        .expect("set new password");
    desktop
        .update_settings(settings)
        .expect("write new password");

    assert_eq!(
        login_status(app.clone(), "secret").await,
        StatusCode::UNAUTHORIZED,
        "old password must stop working without restarting the web server"
    );
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/settings")
                .header(header::COOKIE, old_cookie)
                .body(Body::empty())
                .expect("request with old cookie"),
        )
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::UNAUTHORIZED,
        "sessions issued under the old password are revoked"
    );
    assert_eq!(login_status(app, "rotated").await, StatusCode::OK);
}

#[tokio::test]
async fn password_cleared_on_disk_applies_without_restart() {
    let state = test_state("password-cleared");
    enable_auth(&state);
    let config_path = state.settings_service.config_path().to_path_buf();
    let app = super::build_router(state);
    assert_eq!(
        login_status(app.clone(), "wrong").await,
        StatusCode::UNAUTHORIZED
    );

    let desktop = SettingsService::new_with_config_path(config_path);
    let mut settings = desktop.get_settings();
    settings
        .web_access
        .set_password("")
        .expect("clear password");
    desktop
        .update_settings(settings)
        .expect("write cleared password");

    // 密码清空后不再要求登录：任意口令都返回 authenticated。
    assert_eq!(login_status(app, "wrong").await, StatusCode::OK);
}

fn rotate_password_on_disk(config_path: &std::path::Path, password: &str) {
    let desktop = SettingsService::new_with_config_path(config_path.to_path_buf());
    let mut settings = desktop.get_settings();
    settings
        .web_access
        .set_password(password)
        .expect("set new password");
    desktop
        .update_settings(settings)
        .expect("write new password");
}

async fn login_response(app: axum::Router, password: &str) -> axum::response::Response {
    app.oneshot(
        Request::builder()
            .method("POST")
            .uri("/api/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(format!(
                r#"{{"username":"operator","password":"{password}"}}"#
            )))
            .expect("login request"),
    )
    .await
    .expect("login response")
}

async fn settings_status_with_cookie(app: axum::Router, cookie: &str) -> StatusCode {
    app.oneshot(
        Request::builder()
            .uri("/api/settings")
            .header(header::COOKIE, cookie)
            .body(Body::empty())
            .expect("request with cookie"),
    )
    .await
    .expect("response")
    .status()
}

/// 旧密码核验通过后、建会话前，桌面端把密码改了（只落盘，没有其他请求触发刷新）：
/// 建会话前的强制重读发现版本号变了，拒绝，不留下旧密码会话。
#[tokio::test]
async fn rotation_between_verify_and_insert_rejects_old_password_session() {
    let state = test_state("rotation-race-disk");
    enable_auth(&state);
    let config_path = state.settings_service.config_path().to_path_buf();
    let web_auth = state.web_auth.clone();
    let app = super::build_router(state);

    let hook_path = config_path.clone();
    web_auth.set_before_session_insert_hook(Some(Box::new(move || {
        rotate_password_on_disk(&hook_path, "rotated");
    })));
    let response = login_response(app.clone(), "secret").await;
    web_auth.set_before_session_insert_hook(None);

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(
        response.headers().get(header::SET_COOKIE).is_none(),
        "no cookie may be issued for a password verified against rotated credentials"
    );
    assert!(web_auth.list_sessions(None, None).is_empty());
    assert_eq!(login_status(app, "rotated").await, StatusCode::OK);
}

/// 同上，但轮换在钩子里已被另一个请求的刷新观察到（版本号 +1 + 吊销全部已完成）：
/// 插入时版本号不一致，同样拒绝。
#[tokio::test]
async fn rotation_observed_by_other_request_between_verify_and_insert_rejects_session() {
    let state = test_state("rotation-race-observed");
    enable_auth(&state);
    let config_path = state.settings_service.config_path().to_path_buf();
    let settings_service = state.settings_service.clone();
    let web_auth = state.web_auth.clone();
    let app = super::build_router(state);

    let hook_path = config_path.clone();
    let hook_auth = web_auth.clone();
    let hook_settings = settings_service.clone();
    web_auth.set_before_session_insert_hook(Some(Box::new(move || {
        rotate_password_on_disk(&hook_path, "rotated");
        hook_auth.refresh_web_access(&hook_settings, true);
    })));
    let response = login_response(app.clone(), "secret").await;
    web_auth.set_before_session_insert_hook(None);

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(web_auth.list_sessions(None, None).is_empty());
}

/// 轮换之后立刻用新密码登录建出来的会话，不会被随后（任何请求触发的）刷新误删。
#[tokio::test]
async fn new_password_session_created_right_after_rotation_survives() {
    let state = test_state("rotation-new-session");
    enable_auth(&state);
    let config_path = state.settings_service.config_path().to_path_buf();
    let settings_service = state.settings_service.clone();
    let web_auth = state.web_auth.clone();
    let app = super::build_router(state);
    let old_cookie = login_cookie(app.clone()).await;

    rotate_password_on_disk(&config_path, "rotated");
    let response = login_response(app.clone(), "rotated").await;
    assert_eq!(response.status(), StatusCode::OK);
    let new_cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .expect("session cookie")
        .to_string();

    // 其他请求的强制 / 节流刷新都不能再把它当成「轮换前」的会话吊销
    web_auth.refresh_web_access(&settings_service, true);
    web_auth.refresh_web_access(&settings_service, false);

    assert_eq!(
        settings_status_with_cookie(app.clone(), &new_cookie).await,
        StatusCode::OK
    );
    assert_eq!(
        settings_status_with_cookie(app, &old_cookie).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(web_auth.list_sessions(None, None).len(), 1);
}

/// 强制重读失败时，配置了密码的实例拒绝新的密码登录（无法确认密码仍有效），
/// 但已登录的会话继续可用。
#[tokio::test]
async fn login_rejected_when_forced_settings_reload_fails_but_sessions_survive() {
    let state = test_state("reload-failure");
    enable_auth(&state);
    let config_path = state.settings_service.config_path().to_path_buf();
    let app = super::build_router(state);
    let cookie = login_cookie(app.clone()).await;

    std::fs::write(&config_path, "this is = = not toml [[[").expect("corrupt config");

    let response = login_response(app.clone(), "secret").await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(response.headers().get(header::SET_COOKIE).is_none());
    assert_eq!(
        settings_status_with_cookie(app, &cookie).await,
        StatusCode::OK,
        "existing sessions keep working while the settings file is unreadable"
    );
}
