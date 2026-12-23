use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::mpsc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use super::*;

/// S2b 回退开关：`--db-mode migrate` 恢复打开即迁移；不传时默认 `auto`。
#[test]
fn db_mode_flag_parses_and_defaults_to_auto() {
    let parse = |extra: &[&str]| {
        let mut argv = vec!["cc-panes-web"];
        argv.extend_from_slice(extra);
        Args::try_parse_from(argv).expect("parse args").db_mode
    };
    assert_eq!(parse(&["--db-mode", "migrate"]), db_open::DbMode::Migrate);
    assert_eq!(parse(&["--db-mode", "follower"]), db_open::DbMode::Follower);
    assert_eq!(parse(&["--db-mode", "auto"]), db_open::DbMode::Auto);
    assert!(Args::try_parse_from(["cc-panes-web", "--db-mode", "bogus"]).is_err());
    if std::env::var_os(db_open::DB_MODE_ENV).is_none() {
        assert_eq!(parse(&[]), db_open::DbMode::Auto);
    }
}

/// 随附（`--companion` 或桌面设的环境标记）默认 follower；独立部署照旧迁移；回退开关恢复迁移。
#[test]
fn db_mode_companion_follows_unless_the_fallback_switch_is_on() {
    let mode = |extra: &[&str]| {
        let mut argv = vec!["cc-panes-web"];
        argv.extend_from_slice(extra);
        effective_db_mode(&Args::try_parse_from(argv).expect("parse args"))
    };
    if std::env::var_os(db_open::DB_MODE_ENV).is_none() {
        assert_eq!(mode(&["--companion"]), db_open::EffectiveDbMode::Follower);
        // 只有 app instance id 不算随附（桌面只在 manifest 存在时才设它）。
        assert_eq!(
            mode(&["--app-instance-id", "app-1"]),
            db_open::EffectiveDbMode::Migrate
        );
        assert_eq!(mode(&[]), db_open::EffectiveDbMode::Migrate);
        let from_env = with_companion_marker(
            Args::try_parse_from(["cc-panes-web"]).expect("parse args"),
            true,
        );
        assert_eq!(
            effective_db_mode(&from_env),
            db_open::EffectiveDbMode::Follower
        );
    }
    assert_eq!(
        mode(&["--companion", "--db-mode", "migrate"]),
        db_open::EffectiveDbMode::Migrate
    );
    assert_eq!(
        mode(&["--db-mode", "follower"]),
        db_open::EffectiveDbMode::Follower
    );
}

fn test_dir(name: &str) -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_millis();
    let path = std::env::temp_dir().join(format!("cc-panes-web-{name}-{millis}"));
    std::fs::create_dir_all(&path).expect("create temp dir");
    path.to_string_lossy().to_string()
}

fn test_backend_config(name: &str, daemon_manifest: Option<String>) -> BackendConfig {
    let root = test_dir(name);
    let app_paths = Arc::new(AppPaths::new(Some(root.clone())));
    let cli_registry = Arc::new(CliToolRegistry::new());
    let external_skill_registry = Arc::new(cc_panes_core::services::ExternalSkillRegistry::new(
        cli_registry.clone(),
    ));
    let db = Arc::new(cc_panes_core::repository::Database::new_fallback().expect("db"));
    let todo_service = Arc::new(TodoService::new(Arc::new(TodoRepository::new(db.clone()))));
    BackendConfig {
        app_paths: app_paths.clone(),
        settings_service: Arc::new(SettingsService::new_with_config_path(
            std::path::Path::new(&root).join("config.toml"),
        )),
        provider_service: Arc::new(ProviderService::new(
            std::path::Path::new(&root).join("providers.json"),
        )),
        spec_service: Arc::new(SpecService::new(
            Arc::new(SpecRepository::new(db)),
            todo_service,
        )),
        workspace_service: Arc::new(WorkspaceService::new(app_paths.workspaces_dir())),
        shared_mcp_service: Arc::new(SharedMcpService::new(&app_paths)),
        launch_profile_service: Arc::new(LaunchProfileService::new_with_external_skill_registry(
            app_paths.launch_profiles_path(),
            external_skill_registry,
        )),
        ssh_credential_service: Arc::new(SshCredentialService::new_memory()),
        cli_registry,
        daemon_manifest,
        app_instance_id: None,
    }
}

fn web_access_with_password(allow_lan: bool) -> cc_panes_core::models::settings::WebAccessSettings {
    let mut settings = cc_panes_core::models::settings::WebAccessSettings {
        allow_lan,
        auth_enabled: true,
        ..Default::default()
    };
    settings
        .set_password("test-password")
        .expect("set password");
    settings
}

#[test]
fn resolve_bind_host_defaults_follow_settings() {
    let no_auth = cc_panes_core::models::settings::WebAccessSettings::default();
    assert_eq!(
        resolve_bind_host(None, &no_auth).expect("resolve"),
        "127.0.0.1"
    );
    assert_eq!(
        resolve_bind_host(None, &web_access_with_password(true)).expect("resolve"),
        "0.0.0.0"
    );
}

#[test]
fn resolve_bind_host_allows_explicit_loopback_without_auth() {
    let no_auth = cc_panes_core::models::settings::WebAccessSettings::default();
    assert_eq!(
        resolve_bind_host(Some("127.0.0.1".to_string()), &no_auth).expect("resolve"),
        "127.0.0.1"
    );
}

#[test]
fn resolve_bind_host_rejects_explicit_non_loopback_without_auth() {
    let no_auth = cc_panes_core::models::settings::WebAccessSettings::default();
    let error = resolve_bind_host(Some("0.0.0.0".to_string()), &no_auth)
        .expect_err("must refuse non-loopback bind without password");
    assert!(error.to_string().contains("web password is not configured"));
}

#[test]
fn resolve_bind_host_explicit_non_loopback_matches_default_for_allow_devices() {
    let devices = cc_panes_core::models::settings::WebAccessSettings {
        allow_devices: true,
        ..Default::default()
    };
    assert_eq!(
        resolve_bind_host(None, &devices).expect("resolve"),
        "0.0.0.0"
    );
    assert_eq!(
        resolve_bind_host(Some("0.0.0.0".to_string()), &devices).expect("resolve"),
        "0.0.0.0"
    );
}

#[test]
fn resolve_bind_host_allows_explicit_non_loopback_with_auth() {
    assert_eq!(
        resolve_bind_host(
            Some("0.0.0.0".to_string()),
            &web_access_with_password(false)
        )
        .expect("resolve"),
        "0.0.0.0"
    );
}

#[test]
fn explicit_data_dir_owns_config_path_even_when_missing() {
    let root = test_dir("explicit-data-dir");
    let paths = resolve_web_paths(Some(&root));
    let root_path = PathBuf::from(&root);

    assert_eq!(paths.default_data_dir, Some(root));
    assert_eq!(paths.config_path, Some(root_path.join("config.toml")));
    assert_eq!(paths.source, "cli");
}

fn json_response(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    )
}

fn spawn_daemon_probe_server() -> (SocketAddr, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
    let addr = listener.local_addr().expect("local addr");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let responses = [
            json_response("200 OK", r#"{"status":"ok"}"#),
            json_response(
                "200 OK",
                r#"{"status":"ok","version":"0.1.0","pid":7,"addr":"127.0.0.1:1","startedAt":10,"sessionCount":0}"#,
            ),
        ];
        for response in responses {
            let (mut stream, _) = listener.accept().expect("accept client");
            let mut request_bytes = Vec::new();
            let mut chunk = [0_u8; 1024];
            loop {
                let n = stream.read(&mut chunk).expect("read request");
                if n == 0 {
                    break;
                }
                request_bytes.extend_from_slice(&chunk[..n]);
                if request_bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            tx.send(String::from_utf8(request_bytes).expect("request utf8"))
                .ok();
            stream
                .write_all(response.as_bytes())
                .expect("write response");
        }
    });
    (addr, rx)
}

#[test]
fn default_backend_uses_in_process_output_emitter() {
    let state = create_terminal_backend(
        test_backend_config("in-process", None),
        Arc::new(WsEmitter::new()),
    )
    .expect("backend state");

    assert_eq!(state.output_mode, TerminalOutputMode::Emitter);
    assert!(state.owns_sessions);
}

#[test]
fn daemon_manifest_backend_uses_polling_output_and_probes_daemon() {
    let (addr, rx) = spawn_daemon_probe_server();
    let runtime_dir = test_dir("daemon");
    let manifest_path = std::path::Path::new(&runtime_dir).join("daemon-manifest.json");
    std::fs::write(
        &manifest_path,
        format!(r#"{{"addr":"{addr}","token":"secret","pid":42,"startedAt":100}}"#),
    )
    .expect("write manifest");

    let state = create_terminal_backend(
        test_backend_config(
            "daemon-paths",
            Some(manifest_path.to_string_lossy().to_string()),
        ),
        Arc::new(WsEmitter::new()),
    )
    .expect("backend state");

    assert_eq!(state.output_mode, TerminalOutputMode::Polling);
    assert!(!state.owns_sessions);
    let health = rx.recv().expect("health request");
    assert!(health.starts_with("GET /api/health HTTP/1.1"));
    assert!(!health.contains("Authorization: Bearer"));
    let status = rx.recv().expect("status request");
    assert!(status.starts_with("GET /api/daemon/status HTTP/1.1"));
    assert!(status.contains("Authorization: Bearer secret"));
    // 未随桌面启动：用本进程自己的身份。
    assert!(status.contains(&format!(
        "X-CC-Panes-Instance: {}",
        cc_panes_core::services::app_instance_id()
    )));
}

/// 回归：桌面随附的 web 服务必须以桌面的租约身份访问 daemon，
/// 否则 iPad/浏览器的写入与本进程认领的会话会让单实例用户「自己抢自己」。
#[test]
fn companion_backend_uses_desktop_lease_identity() {
    let (addr, rx) = spawn_daemon_probe_server();
    let runtime_dir = test_dir("daemon-companion");
    let manifest_path = std::path::Path::new(&runtime_dir).join("daemon-manifest.json");
    std::fs::write(
        &manifest_path,
        format!(r#"{{"addr":"{addr}","token":"secret","pid":42,"startedAt":100}}"#),
    )
    .expect("write manifest");
    let mut config = test_backend_config(
        "daemon-companion-paths",
        Some(manifest_path.to_string_lossy().to_string()),
    );
    config.app_instance_id = Some("app-desktop-1".to_string());

    create_terminal_backend(config, Arc::new(WsEmitter::new())).expect("backend state");

    let _health = rx.recv().expect("health request");
    let status = rx.recv().expect("status request");
    assert!(status.contains("X-CC-Panes-Instance: app-desktop-1"));
}

/// 用默认过滤器装一个只在本线程生效的 subscriber，按给定 target 各打一条日志，
/// 返回实际写出来的内容。
fn render_with_default_filter() -> String {
    use std::sync::{Arc as TestArc, Mutex as TestMutex};

    #[derive(Clone, Default)]
    struct Capture(TestArc<TestMutex<Vec<u8>>>);
    impl std::io::Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let capture = Capture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(DEFAULT_LOG_FILTER))
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!(target: "cc_pty::thread", "pty-info-visible");
        tracing::error!(target: "cc_session_host::output_observer", "host-error-visible");
        tracing::info!(target: "cc_session_host::output_reader", "host-info-visible");
        tracing::info!(target: "cc_panes_core::services", "core-info-visible");
        tracing::debug!(target: "cc_pty::thread", "pty-debug-hidden");
        tracing::info!(target: "some_other_crate", "other-info-hidden");
    });
    let bytes = capture.0.lock().unwrap().clone();
    String::from_utf8(bytes).unwrap()
}

/// M3：终端宿主拆成独立 crate 后，`RUST_LOG` 未设置时它们的诊断也得进日志。
#[test]
fn default_log_filter_covers_terminal_host_crates() {
    let output = render_with_default_filter();
    for visible in [
        "pty-info-visible",
        "host-error-visible",
        "host-info-visible",
        "core-info-visible",
    ] {
        assert!(
            output.contains(visible),
            "{visible} missing from:\n{output}"
        );
    }
    for hidden in ["pty-debug-hidden", "other-info-hidden"] {
        assert!(!output.contains(hidden), "{hidden} leaked into:\n{output}");
    }
}
