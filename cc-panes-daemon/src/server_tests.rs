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

/// 跨侧契约：app 侧 control link 发的 hiddenSessions JSON 必须能被这里
/// 解析（两边各自演进时这条测试是唯一的形状锁）。
#[test]
fn control_inbound_hidden_sessions_parses() {
    let msg: ControlInboundMessage =
        serde_json::from_str(r#"{"type":"hiddenSessions","sessions":["s1","s2"]}"#).expect("parse");
    match msg {
        ControlInboundMessage::HiddenSessions { sessions } => {
            assert_eq!(sessions, vec!["s1".to_string(), "s2".to_string()]);
        }
        other => panic!("expected HiddenSessions, got {other:?}"),
    }
}

#[test]
fn control_inbound_shared_mcp_urls_parses() {
    let msg: ControlInboundMessage = serde_json::from_str(
        r#"{"type":"sharedMcpUrls","servers":[{"name":"wechat","url":"http://127.0.0.1:3100/mcp"}]}"#,
    )
    .expect("parse");
    match msg {
        ControlInboundMessage::SharedMcpUrls { servers } => {
            assert_eq!(servers.len(), 1);
            assert_eq!(servers[0].name, "wechat");
            assert_eq!(servers[0].url, "http://127.0.0.1:3100/mcp");
        }
        other => panic!("expected SharedMcpUrls, got {other:?}"),
    }
}

/// docs/123 §7：旧 daemon 忽略新 hello。`ControlInboundMessage` 就是旧 daemon 的
/// 入站解析器（本步没有给它加变体），协议 v1 的每条上行到它这里都只能是 Unknown。
#[test]
fn legacy_inbound_parser_ignores_every_protocol_v1_uplink() {
    for golden in cc_panes_api::control::fixtures::UPLINKS {
        let msg: ControlInboundMessage =
            serde_json::from_str(golden.json).unwrap_or_else(|e| panic!("{}: {e}", golden.file));
        assert!(
            matches!(msg, ControlInboundMessage::Unknown),
            "{} must be ignored by a pre-S7 daemon",
            golden.file
        );
    }
}

#[test]
fn control_inbound_unknown_is_tolerated() {
    let msg: ControlInboundMessage =
        serde_json::from_str(r#"{"type":"futureThing","x":1}"#).expect("parse");
    assert!(matches!(msg, ControlInboundMessage::Unknown));
}
use std::sync::{Arc, Mutex};

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use cc_panes_core::models::TerminalBufferMode;
use cc_panes_core::services::terminal_service::SessionStatus;
use cc_panes_core::services::CreateSessionOutcome;
use cc_panes_core::utils::AppResult;
use tower::ServiceExt;

use super::*;

#[test]
fn app_error_preserves_provider_code_and_safe_params() {
    let error = AppError::coded_with_params(
        "PROVIDER_NOT_FOUND",
        "Provider was not found",
        HashMap::from([
            ("cliTool".to_string(), "claude".to_string()),
            ("providerId".to_string(), "deleted-provider".to_string()),
        ]),
    );

    let (status, Json(body)) = app_error(error);

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "PROVIDER_NOT_FOUND");
    assert_eq!(body["params"]["providerId"], "deleted-provider");
    assert!(!body.to_string().contains("apiKey"));
}

#[test]
fn create_session_response_serializes_an_explicit_null_resolved_model() {
    let value = serde_json::to_value(CreateSessionResponse {
        session_id: "session-native".to_string(),
        reused_existing: false,
        resolved_model_id: None,
        resolved_account_id: None,
        resolved_provider_id: None,
        issued_resume_id: None,
        launch_warnings: Vec::new(),
    })
    .expect("serialize create response");

    assert!(value.get("resolvedModelId").is_some());
    assert!(value["resolvedModelId"].is_null());
}

#[derive(Default)]
pub(super) struct MockTerminalBackend {
    created: Mutex<Vec<CoreCreateSessionRequest>>,
    status_unavailable: AtomicBool,
    preparation_gate: Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
    resolved_model_id: Mutex<Option<String>>,
    resolved_account_id: Mutex<Option<String>>,
    resolved_provider_id: Mutex<Option<String>>,
    writes: Mutex<Vec<(String, String)>>,
    pastes: Mutex<Vec<String>>,
    paste_refusal: Mutex<Option<AppError>>,
    submits: Mutex<Vec<(String, String)>>,
    resizes: Mutex<Vec<(String, u16, u16)>>,
    kills: Mutex<Vec<String>>,
    kill_reasons: Mutex<Vec<(String, KillReason)>>,
    hook_statuses: Mutex<Vec<(String, SessionStatus)>>,
    checkpoints: Mutex<Vec<(String, TerminalCheckpoint)>>,
    recovery_snapshot_calls: Mutex<Vec<String>>,
    resource_policies: Mutex<Vec<(String, SessionResourcePolicy)>>,
}

impl TerminalBackend for MockTerminalBackend {
    fn create_session(&self, request: CoreCreateSessionRequest) -> AppResult<String> {
        self.created.lock().unwrap().push(request);
        Ok("session-1".to_string())
    }

    fn create_session_with_outcome(
        &self,
        request: CoreCreateSessionRequest,
    ) -> AppResult<CreateSessionOutcome> {
        let session_id = self.create_session(request)?;
        Ok(CreateSessionOutcome {
            session_id,
            reused_existing: false,
            resolved_model_id: self.resolved_model_id.lock().unwrap().clone(),
            resolved_account_id: self.resolved_account_id.lock().unwrap().clone(),
            resolved_provider_id: self.resolved_provider_id.lock().unwrap().clone(),
            issued_resume_id: None,
            launch_warnings: Vec::new(),
        })
    }

    fn create_session_published(
        &self,
        request: CoreCreateSessionRequest,
        publisher: &cc_panes_core::services::SessionPublisher,
    ) -> AppResult<cc_panes_core::services::CreateSessionOutcome> {
        if let Some((started, release)) = self.preparation_gate.lock().unwrap().take() {
            started.send(()).unwrap();
            release.recv().unwrap();
        }
        let mut outcome = None;
        publisher("session-1", &mut || {
            outcome = Some(
                self.create_session_with_outcome(request.clone())
                    .map_err(anyhow::Error::new)?,
            );
            Ok(())
        })
        .map_err(AppError::from)?;
        Ok(outcome.expect("published mock session"))
    }

    fn write(&self, session_id: &str, data: &str) -> AppResult<()> {
        self.writes
            .lock()
            .unwrap()
            .push((session_id.to_string(), data.to_string()));
        Ok(())
    }

    fn paste_text(&self, _session_id: &str, text: &str) -> AppResult<()> {
        if let Some(error) = self.paste_refusal.lock().unwrap().take() {
            return Err(error);
        }
        self.pastes.lock().unwrap().push(text.to_string());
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
        self.kills.lock().unwrap().push(session_id.to_string());
        Ok(())
    }

    fn kill_with_reason(&self, session_id: &str, reason: KillReason) -> AppResult<()> {
        self.kill_reasons
            .lock()
            .unwrap()
            .push((session_id.to_string(), reason));
        self.kill(session_id)
    }

    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
        if self.status_unavailable.load(Ordering::Relaxed) {
            return Err(AppError::from("mock status unavailable".to_string()));
        }
        if self.created.lock().unwrap().is_empty() {
            return Ok(Vec::new());
        }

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

    fn get_terminal_flow_diagnostics(
        &self,
        session_id: &str,
    ) -> Option<cc_panes_core::services::terminal_output_flow::OutputFlowDiagnostics> {
        (session_id == "session-1").then(|| {
            cc_panes_core::services::terminal_output_flow::OutputFlowGate::new()
                .diagnostics(session_id)
        })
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
        Ok(Some(TerminalReplaySnapshot {
            data: "\u{1b}[2J".to_string(),
            buffer_mode: TerminalBufferMode::Normal,
        }))
    }

    fn find_session_id_by_launch_id(&self, launch_id: &str) -> AppResult<Option<String>> {
        // 约定：launch id "launch-1" 映射到 "session-1"，其余无。
        Ok((launch_id == "launch-1").then(|| "session-1".to_string()))
    }

    fn apply_hook_status(&self, session_id: &str, status: SessionStatus) -> AppResult<()> {
        self.hook_statuses
            .lock()
            .unwrap()
            .push((session_id.to_string(), status));
        Ok(())
    }

    fn clear_job_memory_warning(&self, session_id: &str) -> AppResult<bool> {
        Ok(session_id == "session-1")
    }

    fn set_resource_policy(
        &self,
        session_id: &str,
        policy: SessionResourcePolicy,
    ) -> AppResult<ResourcePolicyStatus> {
        if session_id == "missing" {
            return Err(AppError::NotFound("Session not found".to_string()));
        }
        self.resource_policies
            .lock()
            .unwrap()
            .push((session_id.to_string(), policy));
        Ok(ResourcePolicyStatus::from_outcome(
            &cc_panes_core::models::PolicyOutcome::Applied,
            &policy,
        ))
    }

    fn store_session_checkpoint(
        &self,
        session_id: &str,
        checkpoint: TerminalCheckpoint,
    ) -> AppResult<StoreCheckpointOutcome> {
        // 约定：只有 "session-1" 存在；anchor 0 模拟 stale 拒收。
        if session_id != "session-1" {
            return Err(AppError::NotFound(format!(
                "Session not found: {session_id}"
            )));
        }
        if checkpoint.anchor_seq == 0 {
            return Ok(StoreCheckpointOutcome::RejectedStaleAnchor);
        }
        let anchor_seq = checkpoint.anchor_seq;
        self.checkpoints
            .lock()
            .unwrap()
            .push((session_id.to_string(), checkpoint));
        Ok(StoreCheckpointOutcome::Accepted { anchor_seq })
    }

    /// 约定同 store：只有 "session-1" 存在，其余返回 None（→ handler 404）。
    fn get_session_recovery_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<cc_panes_core::models::TerminalRecoverySnapshot>> {
        self.recovery_snapshot_calls
            .lock()
            .unwrap()
            .push(session_id.to_string());
        if session_id != "session-1" {
            return Ok(None);
        }
        Ok(Some(cc_panes_core::models::TerminalRecoverySnapshot {
            checkpoint: Some(TerminalCheckpoint {
                checkpoint_epoch: 7,
                anchor_seq: 5,
                snapshot_ansi: "PHOTO".to_string(),
                buffer_mode: TerminalBufferMode::Normal,
                cols: 80,
                rows: 24,
                checkpointed_at_ms: 1,
            }),
            delta: "TAIL".to_string(),
            buffer_mode: TerminalBufferMode::Normal,
            end_seq: 9,
            checkpoint_epoch: 7,
            delta_geometry: None,
            delta_resizes: Vec::new(),
        }))
    }
}

pub(super) fn test_config(
    token: &str,
    addr: &str,
    backend: Arc<MockTerminalBackend>,
) -> DaemonConfig {
    DaemonConfig::new(
        token.to_string(),
        addr.parse().expect("socket addr"),
        backend,
        Arc::new(SshCredentialService::new_memory()),
        Arc::new(WsEmitter::new()),
        "/default/project".to_string(),
    )
}

#[test]
fn settings_reload_due_rate_limits_to_min_interval() {
    let now = Instant::now();
    assert!(settings_reload_due(None, now), "first reload is always due");
    assert!(
        !settings_reload_due(Some(now), now + Duration::from_millis(1999)),
        "second reload inside the window must be skipped"
    );
    assert!(settings_reload_due(
        Some(now),
        now + SETTINGS_RELOAD_MIN_INTERVAL
    ));
}

#[test]
fn reload_settings_if_due_rereads_changed_files_immediately_and_otherwise_once_per_window() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("test-token", "127.0.0.1:12345", backend);
    // 未注册设置服务：静默不动。
    assert!(!config.reload_settings_if_due());

    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    // `writer` 扮演 app：同一份 config.toml 的另一个进程内写者。
    let writer = SettingsService::new_with_config_path(config_path.clone());
    let mut app_settings = writer.get_settings();
    app_settings.terminal.daemon_orphan_ttl_minutes = 30;
    writer.update_settings(app_settings.clone()).unwrap();
    let settings = Arc::new(SettingsService::new_with_config_path(config_path));
    assert_eq!(
        settings.get_settings().terminal.daemon_orphan_ttl_minutes,
        30
    );
    config.set_settings_service(settings.clone());

    // app 改了文件：首次重读立即生效。
    app_settings.terminal.daemon_orphan_ttl_minutes = 50;
    writer.update_settings(app_settings.clone()).unwrap();
    assert!(config.reload_settings_if_due());
    assert_eq!(
        settings.get_settings().terminal.daemon_orphan_ttl_minutes,
        50
    );

    // 2 s 窗口内文件没变：不重读。
    assert!(!config.reload_settings_if_due());

    // 2 s 窗口内文件变了：立刻重读（隐私开关刚打开就建会话不能用旧值，docs/117）。
    app_settings.terminal.daemon_orphan_ttl_minutes = 70;
    writer.update_settings(app_settings).unwrap();
    assert!(config.reload_settings_if_due());
    assert_eq!(
        settings.get_settings().terminal.daemon_orphan_ttl_minutes,
        70
    );
    assert!(!config.reload_settings_if_due());
}

#[tokio::test]
async fn slow_creation_does_not_block_existing_session_operations() {
    let backend = Arc::new(MockTerminalBackend::default());
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *backend.preparation_gate.lock().unwrap() = Some((started_tx, release_rx));
    let config = test_config("test-token", "127.0.0.1:12345", backend.clone());
    let request = Request::builder()
        .method("POST")
        .uri("/api/sessions")
        .header(header::AUTHORIZATION, "Bearer test-token")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::json!({"projectPath":"/test", "cols":80, "rows":24}).to_string(),
        ))
        .unwrap();
    let create = tokio::spawn(router(config.clone()).oneshot(request));
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(Duration::from_secs(5)))
        .await
        .unwrap()
        .unwrap();
    let request = Request::builder()
        .uri("/api/sessions")
        .header(header::AUTHORIZATION, "Bearer test-token")
        .body(Body::empty())
        .unwrap();
    let concurrent =
        tokio::time::timeout(Duration::from_secs(1), router(config).oneshot(request)).await;
    // Always release the blocking mock before checking assertions.
    release_tx.send(()).unwrap();
    let created = create.await.unwrap().unwrap();
    assert_eq!(
        concurrent
            .expect("other sessions must stay responsive")
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(created.status(), StatusCode::CREATED);
    assert_eq!(backend.created.lock().unwrap().len(), 1);
}

/// app → daemon 的创建请求里 `extraMcpServers` 必须原样进 core 请求（不能被 wire 类型丢掉）。
#[tokio::test]
async fn create_session_passes_extra_mcp_servers_to_core_backend() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("test-token", "127.0.0.1:12345", backend.clone());
    let request = Request::builder()
        .method("POST")
        .uri("/api/sessions")
        .header(header::AUTHORIZATION, "Bearer test-token")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::json!({
                "projectPath": "/test",
                "cols": 80,
                "rows": 24,
                "extraMcpServers": [{
                    "name": "ccpanes-mac",
                    "url": "http://192.168.1.2:4000/mcp",
                    "headers": { "Authorization": "Bearer mac-token" }
                }]
            })
            .to_string(),
        ))
        .unwrap();
    let created = router(config).oneshot(request).await.unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created = backend.created.lock().unwrap();
    assert_eq!(created.len(), 1);
    let extra = &created[0].extra_mcp_servers;
    assert_eq!(extra.len(), 1);
    assert_eq!(extra[0].name, "ccpanes-mac");
    assert_eq!(
        extra[0].headers.get("Authorization").map(String::as_str),
        Some("Bearer mac-token")
    );
}

#[tokio::test]
async fn temporary_provider_secrets_route_requires_auth_and_updates_daemon_memory() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = DaemonConfig::new(
        "secret".to_string(),
        "127.0.0.1:12345".parse().expect("socket addr"),
        backend,
        Arc::new(SshCredentialService::new_memory()),
        Arc::new(WsEmitter::new()),
        "/default/project".to_string(),
    );
    // daemon 自己没有可用的钥匙串：只能用主程序推过来的值。
    let store = Arc::new(ProviderSecretStore::unavailable());
    config.set_provider_secret_store(store.clone());
    let body = serde_json::json!({
        "entries": { "p1/account/default/key": "sk-pushed" },
    })
    .to_string();
    let request = |authorized: bool| {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/api/provider-secrets/temporary")
            .header(header::CONTENT_TYPE, "application/json");
        if authorized {
            builder = builder.header(header::AUTHORIZATION, "Bearer secret");
        }
        builder.body(Body::from(body.clone())).expect("request")
    };

    let unauthorized = router(config.clone())
        .oneshot(request(false))
        .await
        .expect("response");
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    assert!(store.load("p1/account/default/key").is_err());

    let accepted = router(config)
        .oneshot(request(true))
        .await
        .expect("response");
    assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        store
            .load("p1/account/default/key")
            .expect("load pushed secret")
            .as_deref(),
        Some("sk-pushed")
    );
}

#[tokio::test]
async fn temporary_ssh_password_route_requires_auth_and_updates_daemon_memory() {
    let backend = Arc::new(MockTerminalBackend::default());
    let credentials = Arc::new(SshCredentialService::new_memory());
    let config = DaemonConfig::new(
        "secret".to_string(),
        "127.0.0.1:12345".parse().expect("socket addr"),
        backend,
        credentials.clone(),
        Arc::new(WsEmitter::new()),
        "/default/project".to_string(),
    );
    let body = serde_json::json!({
        "machineId": "machine-1",
        "password": "temporary-secret",
    })
    .to_string();

    let unauthorized = router(config.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/ssh-credentials/temporary")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.clone()))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let accepted = router(config)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/ssh-credentials/temporary")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, "Bearer secret")
                .body(Body::from(body))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        credentials
            .load_connection_password("machine-1")
            .expect("load password")
            .as_deref(),
        Some("temporary-secret")
    );
}

fn mark_session_live(backend: &MockTerminalBackend) {
    let request = serde_json::from_value(serde_json::json!({
        "projectPath": "/repo",
        "cols": 80,
        "rows": 24
    }))
    .expect("core create request");
    backend
        .create_session(request)
        .expect("mock session creation");
}

fn expected_session_create_request(
    expected_session_id: &str,
    instance_id: &str,
    project_path: &str,
) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/api/sessions")
        .header(header::AUTHORIZATION, "Bearer secret")
        .header(INSTANCE_HEADER, instance_id)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::json!({
                "projectPath": project_path,
                "cols": 80,
                "rows": 24,
                "cliTool": "codex",
                "resumeId": "resume-1",
                "expectedSavedSessionId": expected_session_id,
                "originLayoutId": "layout-current",
                "originTabId": "tab-current",
                "originTerminalPaneId": "leaf-current"
            })
            .to_string(),
        ))
        .expect("request")
}

fn install_test_provenance(config: &DaemonConfig, project_path: &str) {
    config.inner.session_provenance.write().insert(
        "session-1".to_string(),
        TerminalSessionProvenance {
            session_id: "session-1".to_string(),
            daemon_generation: config.inner.started_at,
            birth_nonce: "birth-1".to_string(),
            origin_instance_id: Some("inst-old".to_string()),
            origin_layout_id: Some("layout-origin".to_string()),
            origin_tab_id: Some("tab-origin".to_string()),
            origin_terminal_pane_id: Some("leaf-origin".to_string()),
            project_path: project_path.to_string(),
            runtime_kind: "local".to_string(),
            cli_tool: "codex".to_string(),
            resume_id: Some("resume-1".to_string()),
            created_at_ms: 1,
        },
    );
}

fn checkpoint_upload_request(session_id: &str, anchor_seq: u64, token: bool) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(format!("/api/sessions/{session_id}/checkpoint"))
        .header(header::CONTENT_TYPE, "application/json");
    if token {
        builder = builder.header(header::AUTHORIZATION, "Bearer secret");
    }
    builder
        .body(Body::from(
            serde_json::json!({
                "checkpointEpoch": 7,
                "anchorSeq": anchor_seq,
                "snapshotAnsi": "PHOTO",
                "bufferMode": "normal",
                "cols": 80,
                "rows": 24,
                "checkpointedAtMs": 1,
            })
            .to_string(),
        ))
        .expect("request")
}

#[tokio::test]
async fn checkpoint_upload_accepts_and_returns_anchor_seq() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18094", backend.clone());

    let response = router(config)
        .oneshot(checkpoint_upload_request("session-1", 5, true))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(
        &to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body"),
    )
    .expect("json");
    assert_eq!(body["accepted"], true);
    assert_eq!(body["anchorSeq"], 5);
    let stored = backend.checkpoints.lock().unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].0, "session-1");
    assert_eq!(stored[0].1.snapshot_ansi, "PHOTO");
}

#[tokio::test]
async fn checkpoint_upload_rejection_maps_to_409_with_structured_code() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18095", backend);

    let response = router(config)
        .oneshot(checkpoint_upload_request("session-1", 0, true))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body: serde_json::Value = serde_json::from_slice(
        &to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body"),
    )
    .expect("json");
    assert_eq!(body["code"], "STALE_ANCHOR");
}

#[tokio::test]
async fn checkpoint_upload_requires_token_and_existing_session() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18096", backend);

    let unauthorized = router(config.clone())
        .oneshot(checkpoint_upload_request("session-1", 5, false))
        .await
        .expect("unauthorized response");
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let missing = router(config)
        .oneshot(checkpoint_upload_request("session-nope", 5, true))
        .await
        .expect("missing response");
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

// ===== recovery-snapshot 读链（M3b-3）=====

fn recovery_snapshot_request(session_id: &str, token: bool) -> Request<Body> {
    let mut builder = Request::builder()
        .method("GET")
        .uri(format!("/api/sessions/{session_id}/recovery-snapshot"));
    if token {
        builder = builder.header(header::AUTHORIZATION, "Bearer secret");
    }
    builder.body(Body::empty()).expect("request")
}

async fn json_body(response: axum::response::Response) -> serde_json::Value {
    serde_json::from_slice(
        &to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body"),
    )
    .expect("json")
}

#[tokio::test]
async fn recovery_snapshot_requires_token() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18097", backend.clone());

    let response = router(config)
        .oneshot(recovery_snapshot_request("session-1", false))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(
        backend.recovery_snapshot_calls.lock().unwrap().is_empty(),
        "鉴权失败必须在碰后端之前短路"
    );
}

#[tokio::test]
async fn recovery_snapshot_returns_checkpoint_and_delta_shape() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18098", backend.clone());

    let response = router(config.clone())
        .oneshot(recovery_snapshot_request("session-1", true))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await;
    assert_eq!(body["checkpoint"]["snapshotAnsi"], "PHOTO");
    assert_eq!(body["checkpoint"]["anchorSeq"], 5);
    assert_eq!(body["delta"], "TAIL");
    assert_eq!(body["bufferMode"], "normal");
    assert_eq!(body["endSeq"], 9);
    assert_eq!(body["checkpointEpoch"], 7);
    assert_eq!(
        backend.recovery_snapshot_calls.lock().unwrap().as_slice(),
        ["session-1"]
    );
    // 读快照算活动：不 touch 的话恢复中的会话会被 idle reaper 当死会话收掉。
    assert!(
        config.session_activity_snapshot().contains_key("session-1"),
        "读 recovery-snapshot 必须刷新会话活跃时间"
    );
}

/// 404 必须带结构化 `code=NOT_FOUND`。这是 app 侧区分「会话真没了」与
/// 「旧 daemon 缺这条路由」的**唯一**信号：裸 404 会被判成
/// CHECKPOINT_UNSUPPORTED，把一次正常的会话消失升级成永久能力关断。
#[tokio::test]
async fn recovery_snapshot_missing_session_is_404_with_structured_code() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18099", backend);

    let response = router(config)
        .oneshot(recovery_snapshot_request("session-nope", true))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = json_body(response).await;
    assert_eq!(
        body["code"], "NOT_FOUND",
        "裸 404 会被 app 侧误判成旧 daemon 缺路由"
    );
}

#[tokio::test]
async fn create_with_live_expected_session_claims_and_reuses_it_atomically() {
    let backend = Arc::new(MockTerminalBackend::default());
    mark_session_live(&backend);
    let config = test_config("secret", "127.0.0.1:18085", backend.clone());
    install_test_provenance(&config, "/repo");

    let response = router(config.clone())
        .oneshot(expected_session_create_request(
            "session-1",
            "inst-new",
            "/repo",
        ))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::CREATED);
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let response: CreateSessionResponse = serde_json::from_slice(&bytes).expect("create response");
    assert_eq!(response.session_id, "session-1");
    assert_eq!(
        backend.created.lock().unwrap().len(),
        1,
        "must not spawn a resume PTY"
    );
    assert_eq!(
        config.session_claim_owner("session-1").as_deref(),
        Some("inst-new")
    );
}

#[tokio::test]
async fn missing_expected_session_creates_only_one_replacement_across_requests() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18089", backend.clone());

    let first = router(config.clone())
        .oneshot(expected_session_create_request(
            "missing-session",
            "inst-new",
            "/repo",
        ))
        .await
        .expect("first response");
    assert_eq!(first.status(), StatusCode::CREATED);
    let first: CreateSessionResponse = serde_json::from_slice(
        &to_bytes(first.into_body(), usize::MAX)
            .await
            .expect("first body"),
    )
    .expect("first create response");
    assert_eq!(first.session_id, "session-1");
    assert!(!first.reused_existing);

    let second = router(config.clone())
        .oneshot(expected_session_create_request(
            "missing-session",
            "inst-new",
            "/repo",
        ))
        .await
        .expect("second response");
    assert_eq!(second.status(), StatusCode::CREATED);
    let second: CreateSessionResponse = serde_json::from_slice(
        &to_bytes(second.into_body(), usize::MAX)
            .await
            .expect("second body"),
    )
    .expect("second create response");
    assert_eq!(second.session_id, "session-1");
    assert!(second.reused_existing);
    assert_eq!(backend.created.lock().unwrap().len(), 1);

    let conflict = router(config)
        .oneshot(expected_session_create_request(
            "missing-session",
            "inst-other",
            "/repo",
        ))
        .await
        .expect("conflict response");
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    assert_eq!(backend.created.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn create_with_live_expected_session_fails_closed_on_claim_conflict() {
    let backend = Arc::new(MockTerminalBackend::default());
    mark_session_live(&backend);
    let config = test_config("secret", "127.0.0.1:18086", backend.clone());
    install_test_provenance(&config, "/repo");
    config
        .try_claim_session("session-1", "inst-other", None)
        .expect("initial claim");

    let response = router(config)
        .oneshot(expected_session_create_request(
            "session-1",
            "inst-new",
            "/repo",
        ))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        backend.created.lock().unwrap().len(),
        1,
        "must not spawn after conflict"
    );
}

#[tokio::test]
async fn create_with_live_expected_session_fails_closed_without_provenance() {
    let backend = Arc::new(MockTerminalBackend::default());
    mark_session_live(&backend);
    let config = test_config("secret", "127.0.0.1:18087", backend.clone());

    let response = router(config)
        .oneshot(expected_session_create_request(
            "session-1",
            "inst-new",
            "/repo",
        ))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        backend.created.lock().unwrap().len(),
        1,
        "must not spawn without evidence"
    );
}

#[tokio::test]
async fn create_with_live_expected_session_fails_closed_on_identity_mismatch() {
    let backend = Arc::new(MockTerminalBackend::default());
    mark_session_live(&backend);
    let config = test_config("secret", "127.0.0.1:18088", backend.clone());
    install_test_provenance(&config, "/different-repo");

    let response = router(config)
        .oneshot(expected_session_create_request(
            "session-1",
            "inst-new",
            "/repo",
        ))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        backend.created.lock().unwrap().len(),
        1,
        "must not spawn on mismatch"
    );
}

// ===== 会话写权限租约（docs/61 阶段 2）=====

fn write_request(session: &str, instance: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(format!("/api/sessions/{session}/write"))
        .header(header::AUTHORIZATION, "Bearer secret")
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(instance) = instance {
        builder = builder.header(INSTANCE_HEADER, instance);
    }
    builder
        .body(Body::from(r#"{"data":"hi"}"#))
        .expect("request")
}

fn claim_request(session: &str, body: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(format!("/api/sessions/{session}/claim"))
        .header(header::AUTHORIZATION, "Bearer secret")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("request")
}

/// 向后兼容的核心不变式：没有任何实例 claim 过的会话，写入照旧放行。
/// 否则运行中的旧版客户端会在 daemon 升级瞬间全部失去输入能力。
#[tokio::test]
async fn unclaimed_session_accepts_anonymous_writes() {
    let backend = Arc::new(MockTerminalBackend::default());
    let app = router(test_config("secret", "127.0.0.1:18090", backend.clone()));

    let response = app
        .oneshot(write_request("s1", None))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(backend.writes.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn paste_writes_use_the_paste_path_and_keep_the_refusal_code() {
    let backend = Arc::new(MockTerminalBackend::default());
    let app = router(test_config("secret", "127.0.0.1:18090", backend.clone()));
    let paste = || {
        let mut request = write_request("s1", None);
        *request.body_mut() = Body::from(r#"{"data":"[ref] ","source":"paste"}"#);
        request
    };

    let sent = app.clone().oneshot(paste()).await.expect("response");
    assert_eq!(sent.status(), StatusCode::NO_CONTENT);
    assert_eq!(backend.pastes.lock().unwrap().as_slice(), ["[ref] "]);
    assert!(backend.writes.lock().unwrap().is_empty());

    *backend.paste_refusal.lock().unwrap() =
        Some(AppError::coded("TERMINAL_INPUT_NOT_READY", "not reading"));
    let refused = app.oneshot(paste()).await.expect("response");
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json_body(refused).await["code"], "TERMINAL_INPUT_NOT_READY");
}

#[tokio::test]
async fn claimed_session_rejects_writes_from_other_instances() {
    let backend = Arc::new(MockTerminalBackend::default());
    mark_session_live(&backend);
    let config = test_config("secret", "127.0.0.1:18091", backend.clone());
    let app = router(config);

    let granted = app
        .clone()
        .oneshot(claim_request("session-1", r#"{"appInstanceId":"inst-a"}"#))
        .await
        .expect("response");
    assert_eq!(granted.status(), StatusCode::OK);

    // 持有者可以写
    let owner_write = app
        .clone()
        .oneshot(write_request("session-1", Some("inst-a")))
        .await
        .expect("response");
    assert_eq!(owner_write.status(), StatusCode::NO_CONTENT);

    // 别的实例被挡
    let other_write = app
        .clone()
        .oneshot(write_request("session-1", Some("inst-b")))
        .await
        .expect("response");
    assert_eq!(other_write.status(), StatusCode::CONFLICT);

    // 匿名调用方在有租约时同样被挡
    let anonymous_write = app
        .oneshot(write_request("session-1", None))
        .await
        .expect("response");
    assert_eq!(anonymous_write.status(), StatusCode::CONFLICT);

    assert_eq!(
        backend.writes.lock().unwrap().len(),
        1,
        "只应有持有者的那一次写入"
    );
}

#[tokio::test]
async fn second_instance_cannot_steal_a_live_claim() {
    let backend = Arc::new(MockTerminalBackend::default());
    mark_session_live(&backend);
    let app = router(test_config("secret", "127.0.0.1:18092", backend));

    let first = app
        .clone()
        .oneshot(claim_request("session-1", r#"{"appInstanceId":"inst-a"}"#))
        .await
        .expect("response");
    assert_eq!(first.status(), StatusCode::OK);

    let second = app
        .clone()
        .oneshot(claim_request("session-1", r#"{"appInstanceId":"inst-b"}"#))
        .await
        .expect("response");
    assert_eq!(second.status(), StatusCode::CONFLICT);

    // 同一持有者重复 claim = 续租，幂等
    let renew = app
        .oneshot(claim_request("session-1", r#"{"appInstanceId":"inst-a"}"#))
        .await
        .expect("response");
    assert_eq!(renew.status(), StatusCode::OK);
}

async fn claim_body(response: axum::response::Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json body")
}

/// 用户显式「抢回写权限」：force 无视现持有者转移租约，前任随即失去写权限。
#[tokio::test]
async fn force_claim_takes_over_a_live_claim() {
    let backend = Arc::new(MockTerminalBackend::default());
    mark_session_live(&backend);
    let config = test_config("secret", "127.0.0.1:18097", backend.clone());
    let app = router(config.clone());

    let first = app
        .clone()
        .oneshot(claim_request("session-1", r#"{"appInstanceId":"inst-a"}"#))
        .await
        .expect("response");
    assert_eq!(first.status(), StatusCode::OK);
    let first_body = claim_body(first).await;
    assert!(
        first_body.get("forced").is_none() && first_body.get("previousOwner").is_none(),
        "普通 claim 的响应形状不变：{first_body}"
    );

    let forced = app
        .clone()
        .oneshot(claim_request(
            "session-1",
            r#"{"appInstanceId":"inst-b","force":true}"#,
        ))
        .await
        .expect("response");
    assert_eq!(forced.status(), StatusCode::OK);
    let body = claim_body(forced).await;
    assert_eq!(body["granted"], true);
    assert_eq!(body["forced"], true);
    assert_eq!(body["owner"], "inst-b");
    assert_eq!(body["previousOwner"], "inst-a");
    assert_eq!(
        config.session_claim_owner("session-1").as_deref(),
        Some("inst-b")
    );

    // 前任写入立即被挡；新持有者可写
    let old_owner_write = app
        .clone()
        .oneshot(write_request("session-1", Some("inst-a")))
        .await
        .expect("response");
    assert_eq!(old_owner_write.status(), StatusCode::CONFLICT);
    let new_owner_write = app
        .clone()
        .oneshot(write_request("session-1", Some("inst-b")))
        .await
        .expect("response");
    assert_eq!(new_owner_write.status(), StatusCode::NO_CONTENT);

    // 前任的续租（普通 claim）拿到 409 → 客户端走既有 report_claim_lost 降只读，且不会反抢
    let old_owner_renew = app
        .oneshot(claim_request("session-1", r#"{"appInstanceId":"inst-a"}"#))
        .await
        .expect("response");
    assert_eq!(old_owner_renew.status(), StatusCode::CONFLICT);
    assert_eq!(backend.writes.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn force_claim_on_unclaimed_session_reports_no_previous_owner() {
    let backend = Arc::new(MockTerminalBackend::default());
    mark_session_live(&backend);
    let app = router(test_config("secret", "127.0.0.1:18098", backend));

    let response = app
        .oneshot(claim_request(
            "session-1",
            r#"{"appInstanceId":"inst-a","force":true}"#,
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = claim_body(response).await;
    assert_eq!(body["forced"], true);
    assert!(body.get("previousOwner").is_none(), "{body}");
}

/// force 不放宽「只能 claim 真实存在的会话」。
#[tokio::test]
async fn force_claim_still_rejects_missing_sessions() {
    let backend = Arc::new(MockTerminalBackend::default());
    let app = router(test_config("secret", "127.0.0.1:18099", backend));

    let response = app
        .oneshot(claim_request(
            "missing-session",
            r#"{"appInstanceId":"inst-a","force":true}"#,
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[test]
fn force_claim_ignores_expired_or_self_previous_owner() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18100", backend);

    config
        .try_claim_session("s1", "inst-a", None)
        .expect("claim");
    assert_eq!(config.force_claim_session("s1", "inst-a", None), None);

    config.inner.session_claims.write().insert(
        "s1".to_string(),
        SessionClaim {
            owner: "inst-b".to_string(),
            expires_at: Instant::now() - Duration::from_secs(1),
        },
    );
    assert_eq!(config.force_claim_session("s1", "inst-a", None), None);
    assert_eq!(config.session_claim_owner("s1").as_deref(), Some("inst-a"));
}

#[test]
fn hidden_gate_is_per_connection_even_when_lease_owner_is_shared() {
    use cc_panes_core::constants::events as EV;
    use cc_panes_core::events::EventEmitter;

    // 桌面与随附 web 服务共用同一个租约身份，但各自的 WS 连接身份不同：
    // 桌面切后台上报 hidden 只能掐自己的订阅，web（手机/平板）照常收流。
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18101", backend);
    config
        .try_claim_session("s1", "lease-shared", None)
        .expect("claim");

    let emitter = config.ws_emitter();
    let mut desktop = emitter.subscribe_with_connection("s1", Some("app-desktop".into()));
    let mut web = emitter.subscribe_with_connection("s1", Some("app-web".into()));
    emitter.set_hidden_sessions("app-desktop", &["s1".to_string()]);
    emitter
        .emit(
            EV::TERMINAL_OUTPUT,
            serde_json::json!({ "sessionId": "s1", "data": "hello" }),
        )
        .expect("web subscriber still receives output");

    assert!(
        desktop.try_recv().is_err(),
        "desktop subscription is hidden"
    );
    assert!(
        web.try_recv().is_ok(),
        "web subscription must keep streaming"
    );
    assert!(config.may_write_session("s1", Some("lease-shared")));
}

#[tokio::test]
async fn nonexistent_session_cannot_be_claimed() {
    let backend = Arc::new(MockTerminalBackend::default());
    let app = router(test_config("secret", "127.0.0.1:18093", backend));

    let response = app
        .oneshot(claim_request(
            "missing-session",
            r#"{"appInstanceId":"inst-a"}"#,
        ))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[test]
fn expired_claim_frees_the_session() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18093", backend);

    // TTL 会被 clamp 到下限 5s，所以直接构造一条已过期的租约验证判定逻辑
    config
        .try_claim_session("s1", "inst-a", Some(CLAIM_TTL_MIN_MS))
        .expect("claim granted");
    assert_eq!(config.session_claim_owner("s1").as_deref(), Some("inst-a"));
    assert!(!config.may_write_session("s1", Some("inst-b")));

    config.inner.session_claims.write().insert(
        "s1".to_string(),
        SessionClaim {
            owner: "inst-a".to_string(),
            expires_at: Instant::now() - Duration::from_secs(1),
        },
    );

    assert_eq!(config.session_claim_owner("s1"), None, "过期租约不算持有");
    assert!(
        config.may_write_session("s1", Some("inst-b")),
        "过期后任何实例都能接手"
    );
    assert!(config.live_session_claims().is_empty());
}

#[test]
fn claim_ttl_is_clamped() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18094", backend);

    let too_short = config
        .try_claim_session("s1", "inst-a", Some(1))
        .expect("claim");
    let too_long = config
        .try_claim_session("s2", "inst-a", Some(u64::MAX))
        .expect("claim");

    let now = Instant::now();
    assert!(too_short.expires_at >= now + Duration::from_millis(CLAIM_TTL_MIN_MS / 2));
    assert!(too_long.expires_at <= now + Duration::from_millis(CLAIM_TTL_MAX_MS));
}

#[test]
fn session_teardown_drops_the_claim() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18095", backend);

    config
        .try_claim_session("s1", "inst-a", None)
        .expect("claim");
    config.remove_session_activity("s1");

    assert_eq!(config.session_claim_owner("s1"), None);
    assert!(config.live_session_claims().is_empty());
}

#[test]
fn only_the_owner_can_release() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18096", backend);

    config
        .try_claim_session("s1", "inst-a", None)
        .expect("claim");

    assert!(!config.release_session_claim("s1", "inst-b"));
    assert_eq!(config.session_claim_owner("s1").as_deref(), Some("inst-a"));
    assert!(config.release_session_claim("s1", "inst-a"));
    assert_eq!(config.session_claim_owner("s1"), None);
}

#[test]
fn generate_token_returns_64_hex_chars() {
    let token = generate_token();
    assert_eq!(token.len(), 64);
    assert!(token.chars().all(|char| char.is_ascii_hexdigit()));
}

#[test]
fn manifest_contains_connection_details() {
    let temp_dir =
        std::env::temp_dir().join(format!("cc-panes-daemon-test-{}", current_epoch_millis()));
    let config = test_config(
        "test-token",
        "127.0.0.1:18081",
        Arc::new(MockTerminalBackend::default()),
    );

    let path = write_manifest(&temp_dir, &config).expect("write manifest");
    let data = std::fs::read_to_string(&path).expect("read manifest");
    let manifest: DaemonManifest = serde_json::from_str(&data).expect("parse manifest");

    assert_eq!(manifest.addr, "127.0.0.1:18081");
    assert_eq!(manifest.token, "test-token");
    let _ = std::fs::remove_dir_all(temp_dir);
}

#[tokio::test]
async fn health_reports_identity_matching_manifest_generation() {
    let config = test_config(
        "secret",
        "127.0.0.1:18082",
        Arc::new(MockTerminalBackend::default()),
    );
    let expected_started_at = config.inner.started_at;
    let response = router(config)
        .oneshot(
            Request::builder()
                .uri("/api/health")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let health: HealthResponse = serde_json::from_slice(&bytes).expect("health");
    assert_eq!(health.service, "cc-panes-daemon");
    assert_eq!(health.pid, std::process::id());
    assert_eq!(health.started_at, expected_started_at);
}

/// 脱敏网关（docs/117）：预检路由立刻重读设置并如实回答开关状态；统计路由对不经网关的
/// 会话返回 null。两条都要鉴权。
#[tokio::test]
async fn redact_gateway_routes_require_auth_and_report_the_fresh_setting() {
    let config = test_config(
        "secret",
        "127.0.0.1:18082",
        Arc::new(MockTerminalBackend::default()),
    );
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    let writer = SettingsService::new_with_config_path(config_path.clone());
    let settings = Arc::new(SettingsService::new_with_config_path(config_path));
    config.set_settings_service(settings.clone());
    // 先触发一次限频重读：之后 2 s 内普通路径不会再读文件。
    assert!(config.reload_settings_if_due());
    let mut on = writer.get_settings();
    on.privacy.redact_gateway = true;
    writer.update_settings(on).unwrap();

    let app = router(config);
    let prepare = |auth: bool| {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/api/redact-gateway/prepare");
        if auth {
            builder = builder.header(header::AUTHORIZATION, "Bearer secret");
        }
        builder.body(Body::from("{}")).unwrap()
    };
    let unauthorized = app.clone().oneshot(prepare(false)).await.unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    let response = app.clone().oneshot(prepare(true)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(body["supported"], true);
    assert_eq!(
        body["enabled"], true,
        "prepare must bypass the 2 s reload window"
    );

    let stats = app
        .oneshot(
            Request::builder()
                .uri("/api/sessions/session-1/redactions")
                .header(header::AUTHORIZATION, "Bearer secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stats.status(), StatusCode::OK);
    let body = to_bytes(stats.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&body[..], b"null");
}

#[tokio::test]
async fn launch_env_requires_auth_and_is_null_when_unknown() {
    let app = router(test_config(
        "secret",
        "127.0.0.1:18082",
        Arc::new(MockTerminalBackend::default()),
    ));
    let get = |token: &str| {
        Request::builder()
            .uri("/api/sessions/session-1/launch-env")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    };
    let denied = app.clone().oneshot(get("wrong")).await.unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    let response = app.oneshot(get("secret")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&body[..], b"null");
}

#[tokio::test]
async fn flow_diagnostics_require_auth_and_return_the_daemon_snapshot() {
    let app = router(test_config(
        "secret",
        "127.0.0.1:18082",
        Arc::new(MockTerminalBackend::default()),
    ));
    let unauthorized = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/sessions/session-1/output-flow")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    for (id, exists) in [("session-1", true), ("unknown", false)] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/sessions/{id}/output-flow"))
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let value: Option<cc_panes_core::services::terminal_output_flow::OutputFlowDiagnostics> =
            serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value.is_some(), exists);
        if let Some(value) = value {
            assert_eq!(value.session_id, id);
        }
    }
}

#[tokio::test]
async fn status_requires_bearer_token() {
    let config = test_config(
        "secret",
        "127.0.0.1:18082",
        Arc::new(MockTerminalBackend::default()),
    );
    let app = router(config);

    let unauthorized = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/daemon/status")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let authorized = app
        .oneshot(
            Request::builder()
                .uri("/api/daemon/status")
                .header(header::AUTHORIZATION, "Bearer secret")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(authorized.status(), StatusCode::OK);

    let bytes = to_bytes(authorized.into_body(), usize::MAX)
        .await
        .expect("body");
    let status: DaemonStatus = serde_json::from_slice(&bytes).expect("daemon status");
    assert_eq!(status.status, "ok");
    assert_eq!(status.addr, "127.0.0.1:18082");
    assert_eq!(status.session_count, 0);
}

#[tokio::test]
async fn kill_route_forwards_reason_query_and_defaults_to_unknown() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18090", backend.clone());
    let app = router(config);

    let with_reason = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/sessions/session-1?reason=orphan-reclaim")
                .header(header::AUTHORIZATION, "Bearer secret")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(with_reason.status(), StatusCode::NO_CONTENT);

    let without_reason = app
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/sessions/session-2")
                .header(header::AUTHORIZATION, "Bearer secret")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(without_reason.status(), StatusCode::NO_CONTENT);

    let reasons = backend.kill_reasons.lock().unwrap().clone();
    assert_eq!(
        reasons,
        vec![
            ("session-1".to_string(), KillReason::OrphanReclaim),
            ("session-2".to_string(), KillReason::Unknown),
        ]
    );
}

#[tokio::test]
async fn status_reports_desktop_control_client_count() {
    let config = test_config(
        "secret",
        "127.0.0.1:18091",
        Arc::new(MockTerminalBackend::default()),
    );

    assert_eq!(config.status().desktop_client_count, 0);

    let guard_a = config.register_desktop_client(Some("a".into())).unwrap();
    let guard_b = config.register_desktop_client(None).unwrap();
    assert_eq!(config.status().desktop_client_count, 2);

    drop(guard_a);
    assert_eq!(config.status().desktop_client_count, 1);
    drop(guard_b);
    assert_eq!(config.status().desktop_client_count, 0);
}

async fn idle_request(config: &DaemonConfig, caller: &str) -> bool {
    let response = router(config.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/daemon/shutdown-if-idle")
                .header(header::AUTHORIZATION, "Bearer secret")
                .header(INSTANCE_HEADER, caller)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    serde_json::from_slice::<ShutdownResponse>(&bytes)
        .unwrap()
        .accepted
}

#[tokio::test]
async fn idle_shutdown_rechecks_desktop_identity_and_closes_admission() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18083", backend.clone());
    let signal = config.shutdown_signal();
    let response = router(config.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/daemon/shutdown-if-idle")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let a = config.register_desktop_client(Some("a".into())).unwrap();
    assert_eq!(config.status().desktop_client_count, 1);
    let b = config.register_desktop_client(Some("b".into())).unwrap();
    assert!(!idle_request(&config, "a").await);
    drop(a);
    // Same count as at preflight, but now a different desktop owns the socket.
    assert!(!idle_request(&config, "a").await);
    drop(b);
    let legacy = config.register_desktop_client(None).unwrap();
    assert!(!idle_request(&config, "a").await);
    drop(legacy);
    let _own = config.register_desktop_client(Some("a".into())).unwrap();
    assert!(!*signal.borrow());
    assert!(idle_request(&config, "a").await);
    assert!(*signal.borrow());
    assert!(config.register_desktop_client(Some("b".into())).is_none());
    assert!(!idle_request(&config, "a").await);
    let response = router(config)
        .oneshot(expected_session_create_request("old", "a", "/repo"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(backend.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn idle_shutdown_waits_for_detached_creation_and_protects_published_session() {
    let backend = Arc::new(MockTerminalBackend::default());
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *backend.preparation_gate.lock().unwrap() = Some((started_tx, release_rx));
    let config = test_config("secret", "127.0.0.1:18083", backend.clone());
    let signal = config.shutdown_signal();
    assert_eq!(config.status().session_count, 0);
    let create = tokio::spawn(
        router(config.clone()).oneshot(expected_session_create_request("old", "web", "/repo")),
    );
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(Duration::from_secs(5)))
        .await
        .unwrap()
        .unwrap();
    create.abort();
    let _ = create.await;
    // The HTTP handler is gone, while its blocking task has not registered a PTY yet.
    let accepted = idle_request(&config, "desktop").await;
    release_tx.send(()).unwrap();
    assert!(!accepted);
    tokio::time::timeout(Duration::from_secs(5), async {
        while config.inner.admission.lock().creating != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(config.status().session_count, 1);
    assert!(!idle_request(&config, "desktop").await);
    assert!(!*signal.borrow());
}

#[tokio::test]
async fn idle_shutdown_refuses_unreadable_registry_and_releases_failed_create_slots() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18083", backend.clone());
    backend.status_unavailable.store(true, Ordering::Relaxed);
    assert!(!idle_request(&config, "a").await);
    backend.status_unavailable.store(false, Ordering::Relaxed);
    let first = config.begin_create().unwrap();
    let second = config.begin_create().unwrap();
    drop(first);
    assert!(!idle_request(&config, "a").await);
    drop(second);
    assert!(idle_request(&config, "a").await);
}

#[tokio::test]
async fn idle_shutdown_refuses_while_daemon_hosted_work_is_busy() {
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:18083", backend);
    let busy = Arc::new(AtomicBool::new(true));
    let probe = busy.clone();
    config.add_busy_probe(Arc::new(move || probe.load(Ordering::SeqCst)));
    let signal = config.shutdown_signal();
    assert!(!idle_request(&config, "a").await);
    assert!(!*signal.borrow());
    busy.store(false, Ordering::SeqCst);
    assert!(idle_request(&config, "a").await);
    assert!(*signal.borrow());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_shutdown_and_hosted_work_admission_are_one_decision() {
    use cc_panes_core::services::hosted_work::HOST_STOPPING;
    use std::sync::{mpsc, Barrier};
    let backend = Arc::new(MockTerminalBackend::default());
    let config = test_config("secret", "127.0.0.1:0", backend);

    // Work admitted first (e.g. a mesh message acked, its worker not yet
    // running): every probe says idle, the shutdown is still refused.
    let ticket = config.hosted_work().admit().unwrap();
    assert!(!config.shutdown_if_idle(None));
    assert!(!*config.shutdown_signal().borrow());
    drop(ticket);

    // Shutdown deciding first: an admission arriving mid-decision waits for
    // it and is refused with a retryable error instead of being acked.
    let deciding = Arc::new(Barrier::new(2));
    let (go, wait) = mpsc::channel::<()>();
    let wait = parking_lot::Mutex::new(wait);
    {
        let deciding = deciding.clone();
        config.add_busy_probe(Arc::new(move || {
            deciding.wait();
            wait.lock().recv().unwrap();
            false
        }));
    }
    let stopper = {
        let config = config.clone();
        std::thread::Builder::new()
            .spawn(move || config.shutdown_if_idle(None))
            .unwrap()
    };
    deciding.wait();
    let admitter = {
        let work = config.hosted_work();
        std::thread::Builder::new()
            .spawn(move || work.admit().map(drop))
            .unwrap()
    };
    std::thread::sleep(Duration::from_millis(100));
    go.send(()).unwrap();
    assert!(stopper.join().unwrap());
    assert!(*config.shutdown_signal().borrow());
    let refused = admitter.join().unwrap().unwrap_err();
    assert_eq!(refused.code(), Some(HOST_STOPPING));
}

#[tokio::test]
async fn shutdown_requires_token_and_signals_graceful_shutdown() {
    let config = test_config(
        "secret",
        "127.0.0.1:18083",
        Arc::new(MockTerminalBackend::default()),
    );
    let mut shutdown_rx = config.shutdown_signal();
    // Explicit stop remains unconditional even while an upgrade would be refused.
    let _desktop = config
        .register_desktop_client(Some("other".into()))
        .unwrap();
    let _creation = config.begin_create().unwrap();
    let app = router(config);

    let unauthorized = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/daemon/shutdown")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    assert!(!*shutdown_rx.borrow_and_update());

    let authorized = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/daemon/shutdown")
                .header(header::AUTHORIZATION, "Bearer secret")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(authorized.status(), StatusCode::OK);
    shutdown_rx.changed().await.expect("shutdown signal");
    assert!(*shutdown_rx.borrow_and_update());
}

#[tokio::test]
async fn find_by_launch_and_hook_status_routes_delegate_to_backend() {
    let backend = Arc::new(MockTerminalBackend::default());
    let app = router(test_config("secret", "127.0.0.1:18091", backend.clone()));

    // by-launch 命中 → 200 + sessionId。
    let hit = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/sessions-by-launch/launch-1")
                .header(header::AUTHORIZATION, "Bearer secret")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(hit.status(), StatusCode::OK);
    let bytes = to_bytes(hit.into_body(), usize::MAX).await.expect("body");
    let parsed: FindByLaunchResponse = serde_json::from_slice(&bytes).expect("find response");
    assert_eq!(parsed.session_id, "session-1");

    // by-launch 未命中 → 404。
    let miss = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/sessions-by-launch/nope")
                .header(header::AUTHORIZATION, "Bearer secret")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(miss.status(), StatusCode::NOT_FOUND);

    // hook-status → 204 且被 backend 记录。
    let applied = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sessions/session-1/hook-status")
                .header(header::AUTHORIZATION, "Bearer secret")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"status":"toolRunning"}"#))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(applied.status(), StatusCode::NO_CONTENT);
    let recorded = backend.hook_statuses.lock().unwrap();
    assert_eq!(
        recorded.as_slice(),
        &[("session-1".to_string(), SessionStatus::ToolRunning)]
    );
}

#[tokio::test]
async fn job_memory_warning_clear_route_requires_token_and_reports_cleared_flag() {
    let backend = Arc::new(MockTerminalBackend::default());
    let app = router(test_config("secret", "127.0.0.1:18093", backend.clone()));

    let unauthorized = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sessions/session-1/job-memory-warning/clear")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    for (session, expected) in [("session-1", true), ("other", false)] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/sessions/{session}/job-memory-warning/clear"))
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(parsed["cleared"], expected, "{session}");
    }
}

#[tokio::test]
async fn resource_policy_route_requires_token_maps_missing_session_and_echoes_status() {
    let backend = Arc::new(MockTerminalBackend::default());
    let app = router(test_config("secret", "127.0.0.1:18092", backend.clone()));
    let body = r#"{"lowerPriority":true,"cpuWeight":null,"ecoQos":true}"#;

    // 401：无 token
    let unauthorized = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sessions/session-1/resource-policy")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    assert!(backend.resource_policies.lock().unwrap().is_empty());

    // 404：会话不存在 → 结构化 NOT_FOUND（客户端据此区分"daemon 太旧"）
    let missing = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sessions/missing/resource-policy")
                .header(header::AUTHORIZATION, "Bearer secret")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let bytes = to_bytes(missing.into_body(), usize::MAX)
        .await
        .expect("body");
    let parsed: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(parsed["code"], "NOT_FOUND");

    // 200：策略到达 backend，状态体原样回传
    let applied = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sessions/session-1/resource-policy")
                .header(header::AUTHORIZATION, "Bearer secret")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(applied.status(), StatusCode::OK);
    let bytes = to_bytes(applied.into_body(), usize::MAX)
        .await
        .expect("body");
    let status: ResourcePolicyStatus = serde_json::from_slice(&bytes).expect("status");
    assert_eq!(
        status.outcome,
        cc_panes_core::models::PolicyOutcomeKind::Applied
    );
    assert!(status.eco_qos && status.lower_priority);
    let recorded = backend.resource_policies.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0, "session-1");
    assert!(recorded[0].1.eco_qos);
}

#[tokio::test]
async fn terminal_routes_require_token_and_delegate_to_backend() {
    let backend = Arc::new(MockTerminalBackend::default());
    *backend.resolved_model_id.lock().unwrap() = Some("provider-default".to_string());
    *backend.resolved_account_id.lock().unwrap() = Some("work".to_string());
    *backend.resolved_provider_id.lock().unwrap() = Some("provider-a".to_string());
    let app = router(test_config("secret", "127.0.0.1:18084", backend.clone()));

    let unauthorized = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sessions")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"projectPath":"/repo"}"#))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let created = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sessions")
                .header(header::AUTHORIZATION, "Bearer secret")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"projectPath":"/repo","cols":100,"rows":40,"prompt":"inspect","extraEnv":{"RUNNER_ENV":"1"}}"#,
                ))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(created.status(), StatusCode::CREATED);
    let bytes = to_bytes(created.into_body(), usize::MAX)
        .await
        .expect("body");
    let response: CreateSessionResponse = serde_json::from_slice(&bytes).expect("create response");
    assert_eq!(response.session_id, "session-1");
    assert_eq!(
        response.resolved_model_id.as_deref(),
        Some("provider-default")
    );
    assert_eq!(response.resolved_account_id.as_deref(), Some("work"));
    assert_eq!(response.resolved_provider_id.as_deref(), Some("provider-a"));
    assert_eq!(
        backend.created.lock().unwrap()[0]
            .extra_env
            .as_ref()
            .and_then(|env| env.get("RUNNER_ENV"))
            .map(String::as_str),
        Some("1")
    );

    let status = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/sessions/session-1/status")
                .header(header::AUTHORIZATION, "Bearer secret")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(status.status(), StatusCode::OK);

    let write = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sessions/session-1/write")
                .header(header::AUTHORIZATION, "Bearer secret")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"data":"abc"}"#))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(write.status(), StatusCode::NO_CONTENT);

    let created_requests = backend.created.lock().unwrap();
    assert_eq!(created_requests[0].project_path, "/repo");
    assert_eq!(created_requests[0].cols, 100);
    assert_eq!(created_requests[0].rows, 40);
    assert_eq!(
        created_requests[0].initial_prompt.as_deref(),
        Some("inspect")
    );
    drop(created_requests);
    assert_eq!(
        backend.writes.lock().unwrap().as_slice(),
        &[("session-1".to_string(), "abc".to_string())]
    );
}

#[tokio::test]
async fn daemon_accepts_remote_launch_options() {
    let backend = Arc::new(MockTerminalBackend::default());
    let app = router(test_config("secret", "127.0.0.1:18085", backend.clone()));

    let ssh_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sessions")
                .header(header::AUTHORIZATION, "Bearer secret")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"projectPath":"/repo","ssh":{"host":"example.com","remotePath":"/srv/repo"}}"#,
                ))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(ssh_response.status(), StatusCode::CREATED);

    let wsl_response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sessions")
                .header(header::AUTHORIZATION, "Bearer secret")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"projectPath":"/repo","wsl":{"remotePath":"/mnt/c/repo","distro":"Ubuntu"}}"#,
                ))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(wsl_response.status(), StatusCode::CREATED);

    let created = backend.created.lock().unwrap();
    assert_eq!(created.len(), 2);
    assert_eq!(
        created[0].ssh.as_ref().map(|ssh| ssh.host.as_str()),
        Some("example.com")
    );
    assert_eq!(
        created[0].ssh.as_ref().map(|ssh| ssh.remote_path.as_str()),
        Some("/srv/repo")
    );
    if let Some(wsl) = created[1].wsl.as_ref() {
        assert_eq!(wsl.remote_path.as_str(), "/mnt/c/repo");
        assert_eq!(wsl.distro.as_deref(), Some("Ubuntu"));
    } else {
        assert_eq!(created[1].project_path.as_str(), "/mnt/c/repo");
    }
}

#[tokio::test]
async fn daemon_rejects_combined_ssh_and_wsl_launch_options() {
    let app = router(test_config(
        "secret",
        "127.0.0.1:18086",
        Arc::new(MockTerminalBackend::default()),
    ));

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sessions")
                .header(header::AUTHORIZATION, "Bearer secret")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"projectPath":"/repo","ssh":{"host":"example.com","remotePath":"/repo"},"wsl":{"remotePath":"/repo"}}"#,
                ))
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}
