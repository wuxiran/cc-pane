#![allow(dead_code, unused_imports)]
// This file is copied into src-tauri/examples for its build only. Include the
// actual desktop module tree to test its private menu, host-status command and
// control client. The regular desktop run() entrypoint is deliberately unused.
include!("../src/lib.rs");

use app_menu::{with_macos_app_menu, APP_MENU_PASTE_ID};
use commands::get_orchestrator_status;
use repository::{Database, HistoryRepository, ProjectRepository};
use services::{
    LaunchHistoryService, OrchestratorService, ProjectService, SettingsService,
    TerminalBackendState, TerminalDaemonControlLink,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::Manager;
use utils::AppPaths;

#[tauri::command]
fn gui_receipt(
    app: tauri::AppHandle,
    rendered: bool,
    status: serde_json::Value,
    error: Option<String>,
) -> Result<bool, String> {
    if let Some(error) = error {
        eprintln!("WebView: {error}");
        app.exit(2);
        return Ok(false);
    }
    let link = app.state::<Arc<TerminalDaemonControlLink>>();
    if !link.is_connected() || !GUI_EPHEMERAL.load(Ordering::SeqCst) {
        return Ok(false);
    }
    let client = app
        .state::<Arc<TerminalBackendState>>()
        .daemon_client()
        .unwrap();
    let state = client.status().map_err(|e| e.to_string())?;
    let sid = std::env::var("RB_GUI_SESSION").unwrap();
    if !rendered
        || status["host"] != "daemon"
        || status["lifecycle"] != "ready"
        || state.desktop_client_count != Some(1)
        || state.session_count != 1
        || status["port"]
            != std::env::var("CC_PANES_ORCHESTRATOR_PORT")
                .unwrap()
                .parse::<u16>()
                .unwrap()
        || client
            .get_session_status(&sid)
            .map_err(|e| e.to_string())?
            .is_none()
    {
        return Ok(false);
    }
    let detail = state.orchestrator.unwrap();
    assert!(detail.host && detail.phase == "hosting");
    assert_eq!(status["epoch"].as_i64(), detail.lease_epoch);
    let receipt = serde_json::json!({
        "nativeMenu":true, "persistentWebKit":false, "rendered":true,
        "bundle":app.config().identifier, "daemonPid":state.pid, "desktopPid":std::process::id(),
        "epoch":detail.lease_epoch, "session":sid, "port":detail.port, "desktopCount":1
    });
    let file = std::env::var("RB_GUI_RECEIPT").unwrap();
    std::fs::write(file, receipt.to_string()).map_err(|e| e.to_string())?;
    app.exit(0);
    Ok(true)
}

static GUI_EPHEMERAL: AtomicBool = AtomicBool::new(false);

fn main() -> anyhow::Result<()> {
    use cc_panes_core::models::settings::CliLauncherOverride;
    use cc_panes_core::services::{DaemonTerminalBackend, TerminalDaemonClient};
    use tauri::{WebviewUrl, WebviewWindowBuilder};
    let root = std::path::PathBuf::from(std::env::var("RB_GUI_ROOT")?).canonicalize()?;
    let id = std::env::var("RB_GUI_IDENTIFIER")?;
    anyhow::ensure!(id.starts_with("org.ccpanes.rbgui") && id.len() == 33);
    let context = tauri::generate_context!();
    anyhow::ensure!(
        context.config().identifier == id && context.config().app.windows.is_empty(),
        "test identifier or no-windows overlay missing"
    );
    anyhow::ensure!(std::env::var("HOME")? == root.join("home").to_string_lossy());
    anyhow::ensure!(
        root.join("fixture-id").is_file()
            && std::fs::read_to_string(root.join("fixture-id"))? == id
    );
    let settings = Arc::new(SettingsService::new_with_config_path(
        root.join("config/config.toml"),
    ));
    let data = root.join("data");
    let paths = Arc::new(AppPaths::with_config_dir(
        root.join("config"),
        Some(data.to_string_lossy().into_owned()),
    ));
    let db = Arc::new(Database::new(paths.database_path())?);
    if std::env::args().nth(1).as_deref() == Some("--seed") {
        let mut config = settings.get_settings();
        config.orchestrator.host = "auto".into();
        config.orchestrator.bind_mode = "loopback".into();
        config.general.onboarding_completed = true;
        config.cli_launchers.overrides.insert(
            "codex".into(),
            CliLauncherOverride {
                command: root.join("bin/codex").to_string_lossy().into_owned(),
            },
        );
        settings.replace_settings_verbatim(config)?;
        ProjectService::new(Arc::new(ProjectRepository::new(db)))
            .add_project(root.join("project").to_str().unwrap())
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        return Ok(());
    }
    let client =
        TerminalDaemonClient::from_manifest_path(root.join("runtime/daemon-manifest.json"))?;
    let state = client.status()?;
    anyhow::ensure!(state.pid == std::env::var("RB_GUI_DAEMON_PID")?.parse::<u32>()?);
    let backend = Arc::new(TerminalBackendState::new(Arc::new(
        DaemonTerminalBackend::new(client.clone()),
    )));
    backend.try_enable_daemon(client.clone());
    let orch = Arc::new(OrchestratorService::new(&paths));
    let (handle, _cancel) = services::orchestrator_service::host_coordinator::channel();
    anyhow::ensure!(orch.register_host_coordinator(handle));
    let heavy = Arc::new(services::HeavyJobGateState::new(
        orch.shared_token(),
        Arc::new(services::heavy_job_routes::DisabledHeavyJobEnvironment),
    ));
    let url = context.config().build.dev_url.clone().unwrap();
    anyhow::ensure!(
        url.as_str() == std::env::var("RB_GUI_URL")? && url.host_str() == Some("127.0.0.1")
    );
    let socket = format!("/tmp/{}_si.sock", id.replace('.', "_"));
    anyhow::ensure!(
        !std::path::Path::new(&socket).exists(),
        "test socket is already in use"
    );
    let builder = with_macos_app_menu(tauri::Builder::default())
        .plugin(tauri_plugin_single_instance::init(|app, _, _| app.exit(5)))
        .manage(paths)
        .manage(settings)
        .manage(orch)
        .manage(backend)
        .manage(heavy)
        .manage(Arc::new(services::AcpChatService::new(
            data.join("agent-chats"),
        )))
        .manage(Arc::new(LaunchHistoryService::new(Arc::new(
            HistoryRepository::new(db),
        ))))
        .invoke_handler(tauri::generate_handler![
            get_orchestrator_status,
            gui_receipt
        ])
        .setup(move |app| {
            app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
            let menu = app.menu().expect("native menu");
            let menus = menu.items()?;
            assert!(menus
                .iter()
                .filter_map(|item| item.as_submenu())
                .any(|sub| sub.text().as_deref().ok() == Some("Edit")
                    && sub.get(APP_MENU_PASTE_ID).is_some()));
            services::automation_desktop::install(app.handle());
            let link = Arc::new(TerminalDaemonControlLink::new(app.handle().clone()));
            app.manage(link.clone());
            link.replace_client(client);
            let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.clone()))
                .title("CC-Panes isolated acceptance")
                .visible(false)
                .focused(false)
                .skip_taskbar(true)
                .incognito(true)
                .inner_size(1024., 768.)
                .on_navigation(move |next| next.origin() == url.origin())
                .build()?;
            window.with_webview(|view| unsafe {
                let webkit: &objc2_web_kit::WKWebView = &*view.inner().cast();
                assert!(!webkit.configuration().websiteDataStore().isPersistent());
                GUI_EPHEMERAL.store(true, Ordering::SeqCst);
            })?;
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(45)).await;
                handle.exit(3);
            });
            Ok(())
        });
    builder.run(context)?;
    Ok(())
}
