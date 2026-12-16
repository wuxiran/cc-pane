use std::sync::Mutex;

use cc_panes_core::models::{SavedSession, TerminalBufferMode, TerminalSessionProvenance};
use cc_panes_core::repository::Database;
use cc_panes_core::services::TerminalBackend;
use cc_panes_core::utils::AppPaths;

use super::*;

struct PersistenceTestBackend {
    provenance: TerminalSessionProvenance,
    kills: Mutex<Vec<String>>,
    releases: Mutex<Vec<String>>,
}

impl TerminalBackend for PersistenceTestBackend {
    fn create_session(&self, _request: CreateSessionRequest) -> AppResult<String> {
        unreachable!("persistence tests do not create PTYs")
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

    fn kill(&self, session_id: &str) -> AppResult<()> {
        self.kills.lock().unwrap().push(session_id.to_string());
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
        Ok(Some(TerminalReplaySnapshot {
            data: String::new(),
            buffer_mode: TerminalBufferMode::Normal,
        }))
    }

    fn release_session(&self, session_id: &str) -> AppResult<()> {
        self.releases.lock().unwrap().push(session_id.to_string());
        Ok(())
    }

    fn claims_supported(&self) -> bool {
        true
    }

    fn session_provenance(
        &self,
        _session_id: &str,
    ) -> AppResult<Option<TerminalSessionProvenance>> {
        Ok(Some(self.provenance.clone()))
    }
}

fn persistence_test_backend() -> PersistenceTestBackend {
    PersistenceTestBackend {
        provenance: TerminalSessionProvenance {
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
        },
        kills: Mutex::new(Vec::new()),
        releases: Mutex::new(Vec::new()),
    }
}

fn persistence_test_request(expected_saved_session_id: Option<&str>) -> CreateSessionRequest {
    serde_json::from_value(serde_json::json!({
        "projectPath": "/repo",
        "cols": 80,
        "rows": 24,
        "cliTool": "codex",
        "resumeId": "resume-1",
        "originLayoutId": "layout-current",
        "originTabId": "tab-current",
        "originTerminalPaneId": "leaf-current",
        "expectedSavedSessionId": expected_saved_session_id,
    }))
    .expect("create request")
}

fn persistence_test_service() -> SessionRestoreService {
    let database = Arc::new(Database::new_fallback().expect("database"));
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let app_paths = Arc::new(AppPaths::new(Some(
        std::env::temp_dir()
            .join(format!("cc-panes-terminal-command-{suffix}"))
            .to_string_lossy()
            .to_string(),
    )));
    SessionRestoreService::new(database, app_paths)
}

#[test]
fn reused_session_keeps_its_existing_mutable_layout_observation() {
    let backend = persistence_test_backend();
    let service = persistence_test_service();
    let original_request = persistence_test_request(None);
    let original = SavedSession::from_creation(&original_request, &backend.provenance)
        .expect("original observation");
    service
        .save_initial_observation(&original)
        .expect("save original observation");

    let restore_request = persistence_test_request(Some("session-1"));
    persist_created_session_observation(&backend, &service, &restore_request, "session-1", true)
        .expect("persist reused session");

    let saved = service
        .load_sessions()
        .expect("load sessions")
        .into_iter()
        .find(|session| session.session_id == "session-1")
        .expect("saved session");
    assert_eq!(saved.layout_id.as_deref(), Some("layout-origin"));
    assert_eq!(saved.tab_id, "tab-origin");
    assert_eq!(saved.terminal_pane_id.as_deref(), Some("leaf-origin"));
}

#[test]
fn reused_session_persistence_cleanup_releases_without_killing_pty() {
    let backend = persistence_test_backend();

    cleanup_failed_session_persistence(&backend, "session-1", true)
        .expect("release reused session");

    assert_eq!(
        backend.releases.lock().unwrap().as_slice(),
        &["session-1".to_string()]
    );
    assert!(backend.kills.lock().unwrap().is_empty());
}

#[test]
fn kill_terminal_idempotent_error_classification() {
    // 会话不存在 / 已退出视为成功，其他错误照常上报
    assert!(is_idempotent_kill_error(&AppError::NotFound(
        "Session not found: missing".into()
    )));
    assert!(is_idempotent_kill_error(&AppError::from(
        "process already exited"
    )));
    assert!(!is_idempotent_kill_error(&AppError::from(
        "permission denied"
    )));
}

#[test]
fn summarize_terminal_input_counts_control_characters_without_logging_them() {
    let summary = summarize_terminal_input("\r");
    assert_eq!(summary, serde_json::json!({"charCount": 1, "utf8Bytes": 1}));
}

#[test]
fn summarize_terminal_input_never_includes_input_text_or_bytes() {
    let input = "private-input-marker".repeat(30);
    let summary = summarize_terminal_input(&input);
    assert_eq!(summary.as_object().unwrap().len(), 2);
    assert_eq!(summary["charCount"], input.chars().count());
    assert_eq!(summary["utf8Bytes"], input.len());
    assert!(!summary.to_string().contains("private-input-marker"));
}

#[test]
fn summarize_terminal_input_distinguishes_characters_and_utf8_bytes() {
    let input = "好".repeat(12);
    let summary = summarize_terminal_input(&input);
    assert_eq!(
        summary,
        serde_json::json!({"charCount": 12, "utf8Bytes": 36})
    );
}
