//! Tauri `setup` 回调：应用建好、窗口事件循环开始前的全部步骤。

use super::boot_log::BootLog;
use super::content::{
    extract_bundled_content, install_ui_plugins, remember_resource_dir, upgrade_project_hooks,
    LegacyPluginSources,
};
use super::event_wiring::{
    bind_detected_resume_ids, inject_emitters, notify_agent_chat_turns, record_launch_failures,
    rescue_codex_records, AcpTurnNotifier,
};
use super::import_links::{collect_cold_start_urls, listen_for_import_urls};
use super::orchestrator::start_orchestration;
use super::services::AppServices;
use super::shortcuts::register_quick_terminal_shortcut;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use super::shortcuts::register_screenshot_shortcut;
use super::terminal_daemon::{
    attach_web_access, backfill_session_provenance, connect_terminal_daemon, install_heavy_job_gate,
};
use super::tray::install_tray;
#[cfg(target_os = "macos")]
use crate::macos_window::configure_titlebar_overlay;
use crate::main_window_geometry::restore_main_window_geometry;
use crate::services::{
    self, NotificationService, SessionIndexService, SharedMcpService, TerminalBackendState,
    TerminalService, UsageStatsService,
};
use crate::{commands, emitter, main_window_visibility, webview_reliability};
use std::sync::Arc;
use tauri::Manager;
use tracing::{info, warn};

/// setup 里要用、但托管状态取不到（或要在登记前留下）的东西。
pub(crate) struct SetupContext {
    boot: BootLog,
    legacy_plugins: LegacyPluginSources,
    acp_turns: AcpTurnNotifier,
}

impl SetupContext {
    pub(crate) fn new(boot: BootLog, services: &AppServices) -> Self {
        Self {
            boot,
            legacy_plugins: LegacyPluginSources::new(&services.core),
            acp_turns: AcpTurnNotifier::new(services),
        }
    }
}

/// 步骤之间有先后依赖（先 daemon 再编排、先注入 emitter 再监听事件等），不要重排。
pub(crate) fn setup_app(
    app: &tauri::App,
    context: SetupContext,
) -> Result<(), Box<dyn std::error::Error>> {
    let SetupContext {
        boot,
        legacy_plugins,
        acp_turns,
    } = context;
    watch_transfers(app);
    app.state::<Arc<NotificationService>>()
        .start_mute_watcher(app.handle());
    install_ui_plugins(app, legacy_plugins);

    // Automations 调度循环（30s tick，cron 到期派 headless ACP 会话）。
    services::automation_desktop::install(app.handle());
    notify_agent_chat_turns(app, acp_turns);
    listen_for_import_urls(app);
    collect_cold_start_urls(app);

    boot.replay();
    info!("[boot] +{}ms: setup callback entered", boot.elapsed_ms());

    remember_resource_dir(app);
    upgrade_project_hooks(app);
    extract_bundled_content(app);
    info!("[boot] +{}ms: bundled config extracted", boot.elapsed_ms());

    let tauri_emitter: std::sync::Arc<dyn cc_panes_core::events::EventEmitter> =
        Arc::new(emitter::TauriEmitter::new(app.handle().clone()));
    install_heavy_job_gate(app, &tauri_emitter);
    connect_terminal_daemon(app);
    backfill_session_provenance(app);
    attach_web_access(app);

    prepare_main_window(app)?;

    // ---- 注册 updater 插件（需在 setup 中注册以访问 app handle）----
    #[cfg(desktop)]
    app.handle()
        .plugin(tauri_plugin_updater::Builder::new().build())?;

    inject_emitters(app, tauri_emitter);
    bind_detected_resume_ids(app);
    record_launch_failures(app);
    rescue_codex_records(app);
    info!(
        "[boot] +{}ms: emitters injected + workspace watcher started",
        boot.elapsed_ms()
    );

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    register_screenshot_shortcut(app);
    register_quick_terminal_shortcut(app);

    start_orchestration(app)?;
    info!("[boot] +{}ms: orchestrator started", boot.elapsed_ms());

    start_shared_mcp(app);
    info!(
        "[boot] +{}ms: shared MCP servers started",
        boot.elapsed_ms()
    );

    /* ---- 资源监控定时推送 已禁用（macOS 卡顿排查）----
    {
        let term_svc = app.state::<Arc<TerminalService>>().inner().clone();
        let proc_svc = app.state::<Arc<ProcessMonitorService>>().inner().clone();
        let app_handle = app.handle().clone();
        tauri::async_runtime::spawn(async move {
            use tokio::time::{interval, Duration};
            let mut ticker = interval(Duration::from_secs(3));
            let refreshing = Arc::new(std::sync::atomic::AtomicBool::new(false));
            loop {
                ticker.tick().await;
                let pids = term_svc.get_active_pids();
                if pids.is_empty() {
                    continue;
                }
                if refreshing.load(std::sync::atomic::Ordering::Relaxed) {
                    warn!("[resource-monitor] previous refresh still running, skipping");
                    continue;
                }
                let pid_count = pids.len();
                let t0 = std::time::Instant::now();
                proc_svc.update_tracked_pids(pids);
                let proc_svc_clone = proc_svc.clone();
                let refreshing_clone = refreshing.clone();
                let app_handle_clone = app_handle.clone();
                refreshing.store(true, std::sync::atomic::Ordering::Relaxed);
                tauri::async_runtime::spawn(async move {
                    let result = tauri::async_runtime::spawn_blocking(move || {
                        proc_svc_clone.refresh_resource_stats()
                    })
                    .await;
                    refreshing_clone
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                    if let Ok(Ok(stats)) = result {
                        let elapsed = t0.elapsed().as_millis();
                        if elapsed > 2000 {
                            warn!(
                                "[resource-monitor] slow refresh: {} pids in {}ms",
                                pid_count, elapsed
                            );
                        } else {
                            debug!(
                                "[resource-monitor] refreshed {} pids in {}ms",
                                pid_count, elapsed
                            );
                        }
                        let _ = app_handle_clone.emit("resource-stats", &stats);
                    }
                });
            }
        });
    }
    */

    info!("[boot] resource monitor DISABLED (macOS perf test)");

    start_usage_jobs(app);
    info!(
        "[boot] +{}ms: usage stats, session index, and background jobs started",
        boot.elapsed_ms()
    );

    install_tray(app)?;
    let open_at_login = app
        .state::<Arc<cc_panes_core::services::SettingsService>>()
        .get_settings()
        .general
        .auto_start;
    services::background_startup::refresh_app_login_item(open_at_login);

    #[cfg(target_os = "macos")]
    configure_titlebar_overlay(app);

    if let Some(window) = app.get_webview_window("main") {
        commands::apply_main_window_material(&window);
    }

    restore_main_window_geometry(app.handle());
    crate::login_launch::finish(app);

    info!("[boot] +{}ms: === setup complete ===", boot.elapsed_ms());
    Ok(())
}

/// 文件传输：手机传上来的文件弹通知、记录变化通知界面刷新（docs/119）
fn watch_transfers(app: &tauri::App) {
    let transfers = app
        .state::<Arc<cc_panes_core::services::TransferService>>()
        .inner()
        .clone();
    let notifications = app.state::<Arc<NotificationService>>().inner().clone();
    let settings = app
        .state::<Arc<cc_panes_core::services::SettingsService>>()
        .inner()
        .clone();
    crate::services::transfer_watch::spawn(
        app.handle().clone(),
        transfers,
        notifications,
        settings,
    );
}

/// 主窗口：去原生装饰、WebView 崩溃恢复、可见性跟踪。
fn prepare_main_window(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    // ---- 强制关闭原生窗口装饰（兜底：防 tauri.dev.conf.json 配置合并丢失 decorations: false）----
    // macOS 用 traffic light 原生装饰，不强制；只对 Windows / Linux 兜底。
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    if let Some(main_window) = app.get_webview_window("main") {
        let _ = main_window.set_decorations(false);
    }

    webview_reliability::install_main_webview_process_failed_handler(app.handle())?;
    if let Some(main_window) = app.get_webview_window("main") {
        if let Err(error) = main_window_visibility::install(&main_window) {
            warn!("[window-visibility] install failed: {error}");
        }
    }
    Ok(())
}

/// 共享 MCP Server 启动
fn start_shared_mcp(app: &tauri::App) {
    let svc = app.state::<Arc<SharedMcpService>>().inner().clone();
    let term_svc = app.state::<Arc<TerminalService>>().inner().clone();
    let backend = app.state::<Arc<TerminalBackendState>>().inner().clone();
    services::shared_mcp_ownership::start(svc.clone(), backend);
    // 注入到 TerminalService
    term_svc.set_shared_mcp_service(svc);
}

/// Usage stats background jobs
///
/// 必须在 tokio runtime 内调（内部用 tokio::spawn），否则 panic "no reactor running"
fn start_usage_jobs(app: &tauri::App) {
    {
        let svc = app.state::<Arc<UsageStatsService>>().inner().clone();
        tauri::async_runtime::spawn(async move {
            svc.start_background_tasks();
        });
    }
    {
        let svc = app.state::<Arc<SessionIndexService>>().inner().clone();
        tauri::async_runtime::spawn(async move {
            svc.start_background_tasks();
        });
    }
}
