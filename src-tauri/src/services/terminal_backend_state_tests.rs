use std::sync::atomic::{AtomicUsize, Ordering};

use crate::models::{CliTool, CreateSessionRequest, TerminalReplaySnapshot};
use crate::services::terminal_service::SessionOutput;
use crate::services::{SessionStatusInfo, TerminalBackend};
use crate::utils::{AppError, AppResult};
use cc_panes_core::models::LaunchProviderSelection;

use super::*;

struct MockBackend;

struct FailingBackend {
    calls: Arc<AtomicUsize>,
    message: &'static str,
}

impl TerminalBackend for MockBackend {
    fn create_session(&self, _request: CreateSessionRequest) -> AppResult<String> {
        Ok("mock-session".to_string())
    }

    fn write(&self, _session_id: &str, _data: &str) -> AppResult<()> {
        Ok(())
    }

    fn submit_text_to_session(&self, _session_id: &str, _text: &str) -> AppResult<()> {
        Ok(())
    }

    fn resize(&self, _session_id: &str, _cols: u16, _rows: u16) -> AppResult<()> {
        Ok(())
    }

    fn kill(&self, _session_id: &str) -> AppResult<()> {
        Ok(())
    }

    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
        Ok(Vec::new())
    }

    fn get_session_status(&self, _session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
        Ok(None)
    }

    fn get_session_output(&self, session_id: &str, _lines: usize) -> AppResult<SessionOutput> {
        Ok(SessionOutput {
            exited: None,
            retained: None,
            session_id: session_id.to_string(),
            lines: vec!["ready".to_string()],
        })
    }

    fn get_session_replay_snapshot(
        &self,
        _session_id: &str,
    ) -> AppResult<Option<TerminalReplaySnapshot>> {
        Ok(None)
    }
}

impl TerminalBackend for FailingBackend {
    fn create_session(&self, _request: CreateSessionRequest) -> AppResult<String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(AppError::from(self.message))
    }

    fn write(&self, _session_id: &str, _data: &str) -> AppResult<()> {
        Ok(())
    }

    fn submit_text_to_session(&self, _session_id: &str, _text: &str) -> AppResult<()> {
        Ok(())
    }

    fn resize(&self, _session_id: &str, _cols: u16, _rows: u16) -> AppResult<()> {
        Ok(())
    }

    fn kill(&self, _session_id: &str) -> AppResult<()> {
        Ok(())
    }

    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
        Ok(Vec::new())
    }

    fn get_session_status(&self, _session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
        Ok(None)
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
    ) -> AppResult<Option<TerminalReplaySnapshot>> {
        Ok(None)
    }
}

fn test_request() -> CreateSessionRequest {
    CreateSessionRequest {
        launch_cwd: None,
        launch_id: None,
        project_path: "/tmp/project".to_string(),
        cols: 80,
        rows: 24,
        workspace_name: None,
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        provider_selection: LaunchProviderSelection::None,
        launch_profile_id: None,
        workspace_path: None,
        workspace_snapshot_id: None,
        origin_layout_id: None,
        origin_tab_id: None,
        origin_terminal_pane_id: None,
        expected_saved_session_id: None,
        launch_claude: false,
        cli_tool: CliTool::None,
        resume_id: None,
        skip_mcp: true,
        append_system_prompt: None,
        initial_prompt: None,
        yolo_mode: None,
        adapter_options: None,
        extra_env: None,
        ssh: None,
        wsl: None,
        extra_mcp_servers: Vec::new(),
    }
}

fn daemon_state(backend: Arc<dyn TerminalBackend>) -> TerminalBackendState {
    TerminalBackendState {
        inner: Arc::new(RwLock::new(TerminalBackendStateInner {
            backend,
            kind: TerminalBackendKind::Daemon,
            daemon_client: Some(TerminalDaemonClient::new("127.0.0.1:1", "old-token")),
        })),
        daemon_upgrade_lock: Arc::new(Mutex::new(())),
        remote: Arc::default(),
    }
}

fn launch_profiles_with(profiles: serde_json::Value) -> (tempfile::TempDir, LaunchProfileService) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("launch-profiles.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({ "profiles": profiles })).unwrap(),
    )
    .unwrap();
    let service = LaunchProfileService::new(path);
    (root, service)
}

fn profile(id: &str, cli: &str, yolo: bool, is_default: bool) -> serde_json::Value {
    serde_json::json!({
        "id": id, "name": id, "targetTools": [cli], "yoloMode": yolo,
        "isDefault": is_default,
        "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-01T00:00:00Z",
    })
}

#[test]
fn pin_effective_yolo_uses_desktop_default_profile_for_quick_start() {
    // 复现事故：「开始」快捷按钮既不带 launchProfileId 也不带 yoloMode。
    let (_root, profiles) = launch_profiles_with(serde_json::json!([
        profile("agy-default", "antigravity", true, true),
        profile("claude-default", "claude", false, true),
    ]));
    let mut request = test_request();
    request.cli_tool = CliTool::Antigravity;
    profiles.pin_effective_yolo_mode(&mut request, None);
    assert_eq!(request.yolo_mode, Some(true));

    let mut request = test_request();
    request.cli_tool = CliTool::Claude;
    profiles.pin_effective_yolo_mode(&mut request, None);
    assert_eq!(request.yolo_mode, Some(false));
}

#[test]
fn pin_effective_yolo_respects_explicit_override_and_plain_shell() {
    let (_root, profiles) = launch_profiles_with(serde_json::json!([profile(
        "agy-default",
        "antigravity",
        true,
        true
    ),]));
    let mut request = test_request();
    request.cli_tool = CliTool::Antigravity;
    request.yolo_mode = Some(false);
    profiles.pin_effective_yolo_mode(&mut request, None);
    assert_eq!(
        request.yolo_mode,
        Some(false),
        "explicit per-launch override wins"
    );

    let mut request = test_request();
    profiles.pin_effective_yolo_mode(&mut request, None);
    assert_eq!(request.yolo_mode, None, "plain shell is left to the daemon");
}

#[test]
fn pin_effective_yolo_follows_explicit_profile_and_falls_back_to_false() {
    let (_root, profiles) = launch_profiles_with(serde_json::json!([
        profile("agy-default", "antigravity", false, true),
        profile("agy-yolo", "antigravity", true, false),
    ]));
    let mut request = test_request();
    request.cli_tool = CliTool::Antigravity;
    request.launch_profile_id = Some("agy-yolo".to_string());
    profiles.pin_effective_yolo_mode(&mut request, None);
    assert_eq!(request.yolo_mode, Some(true));

    // 没有任何匹配的配置：与 daemon 口径一致，YOLO = false（不留给可能过期的 daemon 去猜）。
    let mut request = test_request();
    request.cli_tool = CliTool::Codex;
    profiles.pin_effective_yolo_mode(&mut request, None);
    assert_eq!(request.yolo_mode, Some(false));
}

#[test]
fn terminal_backend_state_preserves_backend_trait_object() {
    let state = TerminalBackendState::new(Arc::new(MockBackend));

    let output = state
        .backend()
        .get_session_output("session-1", 10)
        .expect("output");

    assert_eq!(output.session_id, "session-1");
    assert_eq!(output.lines, vec!["ready"]);
}

#[test]
fn daemon_flag_parser_accepts_only_explicit_truthy_values() {
    assert!(is_truthy_daemon_flag("1"));
    assert!(is_truthy_daemon_flag("true"));
    assert!(is_truthy_daemon_flag("TRUE"));
    assert!(is_truthy_daemon_flag("yes"));
    assert!(is_truthy_daemon_flag("YES"));
    assert!(!is_truthy_daemon_flag("0"));
    assert!(!is_truthy_daemon_flag("false"));
    assert!(!is_truthy_daemon_flag(""));
}

#[test]
fn terminal_backend_state_can_switch_to_daemon_backend() {
    let state = TerminalBackendState::new(Arc::new(MockBackend));
    assert_eq!(state.kind(), TerminalBackendKind::InProcess);

    state.try_enable_daemon(TerminalDaemonClient::new("127.0.0.1:1", "token"));

    assert_eq!(state.kind(), TerminalBackendKind::Daemon);
}

#[test]
fn recovery_declined_returns_original_business_error() {
    let calls = Arc::new(AtomicUsize::new(0));
    let state = daemon_state(Arc::new(FailingBackend {
        calls: calls.clone(),
        message: "business error",
    }));
    let recovery_checks = AtomicUsize::new(0);

    let error = state
        .create_session_recovering(
            test_request(),
            |_| {
                recovery_checks.fetch_add(1, Ordering::SeqCst);
                None
            },
            |_| {},
        )
        .err()
        .expect("business error must be preserved");

    assert!(error.to_string().contains("business error"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(recovery_checks.load(Ordering::SeqCst), 1);
}

#[test]
fn outage_retries_once_and_returns_the_recovered_backend() {
    let first_calls = Arc::new(AtomicUsize::new(0));
    let state = daemon_state(Arc::new(FailingBackend {
        calls: first_calls.clone(),
        message: "daemon down",
    }));
    let recovered_backend: Arc<dyn TerminalBackend> = Arc::new(MockBackend);
    let expected_backend = recovered_backend.clone();
    let recovery_calls = AtomicUsize::new(0);

    let created = state
        .create_session_recovering(
            test_request(),
            |_| {
                recovery_calls.fetch_add(1, Ordering::SeqCst);
                Some(RecoveredTerminalDaemon {
                    client: TerminalDaemonClient::new("127.0.0.1:2", "new-token"),
                    backend: recovered_backend,
                })
            },
            |_| {},
        )
        .expect("recovered session");

    assert_eq!(created.session_id, "mock-session");
    assert!(Arc::ptr_eq(&created.backend, &expected_backend));
    assert!(Arc::ptr_eq(&state.backend(), &expected_backend));
    assert_eq!(state.daemon_client().unwrap().addr(), "127.0.0.1:2");
    assert_eq!(first_calls.load(Ordering::SeqCst), 1);
    assert_eq!(recovery_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn recovered_backend_failure_is_not_retried_again() {
    let first_calls = Arc::new(AtomicUsize::new(0));
    let recovered_calls = Arc::new(AtomicUsize::new(0));
    let state = daemon_state(Arc::new(FailingBackend {
        calls: first_calls.clone(),
        message: "daemon down",
    }));
    let recovered_backend: Arc<dyn TerminalBackend> = Arc::new(FailingBackend {
        calls: recovered_calls.clone(),
        message: "retry failed",
    });
    let recovery_calls = AtomicUsize::new(0);
    let control_link_updates = AtomicUsize::new(0);

    let error = state
        .create_session_recovering(
            test_request(),
            |_| {
                recovery_calls.fetch_add(1, Ordering::SeqCst);
                Some(RecoveredTerminalDaemon {
                    client: TerminalDaemonClient::new("127.0.0.1:2", "new-token"),
                    backend: recovered_backend,
                })
            },
            |_| {
                control_link_updates.fetch_add(1, Ordering::SeqCst);
            },
        )
        .err()
        .expect("second failure must be returned");

    assert!(error.to_string().contains("retry failed"));
    assert_eq!(first_calls.load(Ordering::SeqCst), 1);
    assert_eq!(recovered_calls.load(Ordering::SeqCst), 1);
    assert_eq!(recovery_calls.load(Ordering::SeqCst), 1);
    assert_eq!(control_link_updates.load(Ordering::SeqCst), 1);
}
