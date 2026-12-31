//! 注入 EventEmitter / SessionNotifier，并把终端事件落到任务与启动历史。

use super::services::AppServices;
use crate::ccchan_service::{CCChanService, CcChanSessionNotifier};
use crate::commands;
use crate::emitter::TauriSessionNotifier;
use crate::services::{
    self, HistoryWatchManager, LaunchHistoryService, NotificationService, PiRpcEventBridge,
    PiRpcService, PortPreviewService, SettingsService, TaskBindingService, TerminalBackendState,
    TerminalDaemonEventBridge, TerminalService, WorkspaceService,
};
use crate::utils::AppPaths;
use std::sync::Arc;
use tauri::{Emitter, Manager};
use tracing::{debug, warn};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerminalLifecycleEventPayload {
    session_id: String,
    #[serde(default)]
    exit_code: Option<i32>,
}

/// Keep TaskBinding terminal outcomes durable even while the frontend is not
/// listening. `session-killed` intentionally uses -1 because that event has
/// no process exit code; a later terminal-exit event can replace it.
fn record_task_binding_terminal_exit(
    service: Arc<TaskBindingService>,
    payload: &str,
    event_name: &'static str,
) {
    // In auto mode the daemon records exits at the PTY source. A desktop
    // without its own term must never write a mirrored exit (or proxy it back).
    if !service.writer().has_local_writer() {
        return;
    }
    let payload = match serde_json::from_str::<TerminalLifecycleEventPayload>(payload) {
        Ok(payload) if !payload.session_id.trim().is_empty() => payload,
        Ok(_) => {
            warn!(event_name, "terminal lifecycle event missing sessionId");
            return;
        }
        Err(error) => {
            warn!(event_name, error = %error, "invalid terminal lifecycle event payload");
            return;
        }
    };
    let session_id = payload.session_id;
    let exit_code = payload.exit_code.unwrap_or(-1);

    tauri::async_runtime::spawn_blocking(move || {
        match service.record_terminal_exit(&session_id, exit_code) {
            Ok(Some(binding)) => debug!(
                event_name,
                session_id,
                binding_id = %binding.id,
                status = %binding.status,
                exit_code,
                "persisted TaskBinding terminal outcome"
            ),
            Ok(None) => {}
            Err(error) => warn!(
                event_name,
                session_id,
                exit_code,
                error = %error,
                "failed to persist TaskBinding terminal outcome"
            ),
        }
    });
}

/// Agent Chat 回合通知需要的服务。
pub(super) struct AcpTurnNotifier {
    acp_chat_notify: Arc<services::AcpChatService>,
    notification_for_acp: Arc<NotificationService>,
    settings_for_acp: Arc<SettingsService>,
}

impl AcpTurnNotifier {
    pub(super) fn new(services: &AppServices) -> Self {
        Self {
            acp_chat_notify: services.tasks.acp_chat_service.clone(),
            notification_for_acp: services.tools.notification_service.clone(),
            settings_for_acp: services.core.settings_service.clone(),
        }
    }
}

/// ACP chat 回合结束/失败 → 桌面通知（走通用 trigger 闸门：
/// enabled / only_when_unfocused / 10s dedupe）。
pub(super) fn notify_agent_chat_turns(app: &tauri::App, acp: AcpTurnNotifier) {
    let AcpTurnNotifier {
        acp_chat_notify,
        notification_for_acp,
        settings_for_acp,
    } = acp;
    let notification = notification_for_acp.clone();
    let settings = settings_for_acp.clone();
    let handle = app.handle().clone();
    acp_chat_notify.set_turn_notifier(Box::new(move |notice| {
        let (kind, title) = if notice.is_error {
            ("agent_chat_error", "❗ Agent Chat")
        } else {
            ("agent_chat_turn_end", "✅ Agent Chat")
        };
        let body: String = format!("{}: {}", notice.engine_id, notice.detail)
            .chars()
            .take(120)
            .collect();
        let _ = notification.trigger(
            &handle,
            &settings,
            services::NotificationRequest {
                kind: kind.to_string(),
                title: title.to_string(),
                body: Some(body),
                source: Some("agent-chat".to_string()),
                scope: Some("session".to_string()),
                dedupe_key: Some(format!("acp:{}:{kind}", notice.chat_id)),
                group_key: None,
                only_when_unfocused: None,
                metadata: None,
                session_id: None,
                requires_input: None,
                input_placeholder: None,
            },
        );
    }));
}

/// 注入 EventEmitter 和 SessionNotifier（setup 中才有 AppHandle）
pub(super) fn inject_emitters(
    app: &tauri::App,
    tauri_emitter: Arc<dyn cc_panes_core::events::EventEmitter>,
) {
    let app_handle = app.handle().clone();
    forward_claim_lost(&app_handle);
    let history_watch_manager = app.state::<Arc<HistoryWatchManager>>().inner().clone();
    app.manage(Arc::new(TerminalDaemonEventBridge::new(
        app_handle.clone(),
        history_watch_manager.clone(),
    )));
    start_performance_recorder(app);
    start_heavy_command_ledger(app);
    // 注入到 TerminalService
    let term_svc = app.state::<Arc<TerminalService>>();
    term_svc.set_emitter(tauri_emitter.clone());
    let tb_svc = app.state::<Arc<TaskBindingService>>();
    tb_svc.set_emitter(tauri_emitter.clone());
    let workbench = app
        .state::<Arc<cc_panes_core::services::WorkbenchService>>()
        .inner()
        .clone();
    workbench.set_emitter(tauri_emitter.clone());
    crate::services::workbench_scheduler::start(workbench);
    let tab_schedules = app
        .state::<Arc<cc_panes_core::services::TabScheduleService>>()
        .inner()
        .clone();
    tab_schedules.set_emitter(tauri_emitter.clone());
    crate::services::tab_scheduler::start(tab_schedules);
    app.manage(Arc::new(PiRpcEventBridge::new(
        app_handle.clone(),
        app.state::<Arc<PiRpcService>>().inner().clone(),
        tb_svc.inner().clone(),
    )));
    record_terminal_exits(app);
    install_session_notifier(app, history_watch_manager);
    show_ccchan_on_startup(app);

    // ---- 启动 workspace 目录监控 ----
    let ws_svc = app.state::<Arc<WorkspaceService>>();
    ws_svc.start_watcher(tauri_emitter);
}

fn forward_claim_lost(app_handle: &tauri::AppHandle) {
    let claim_event_handle = app_handle.clone();
    cc_panes_core::services::set_claim_lost_hook(Box::new(move |session_id| {
        let _ = claim_event_handle.emit(
            "terminal-claim-lost",
            serde_json::json!({ "sessionId": session_id }),
        );
    }));
}

fn start_performance_recorder(app: &tauri::App) {
    match app.path().app_log_dir() {
        Ok(directory) => {
            let recorder = services::performance_recorder::PerformanceRecorder::start(
                directory.join("performance"),
                app.state::<Arc<AppPaths>>()
                    .runtime_dir()
                    .join("daemon-manifest.json"),
                app.package_info().version.to_string(),
                app.state::<Arc<TerminalDaemonEventBridge>>()
                    .inner()
                    .clone(),
            );
            app.manage(recorder);
        }
        Err(error) => warn!(%error, "performance recorder directory unavailable"),
    }
}

/// 重负载命令台账（docs/107 P2b）：hook 记录器 + 边沿触发采样器。
/// 两者各自持独立 SystemStatsService / 线程，不与弹层、recorder 共享实例。
fn start_heavy_command_ledger(app: &tauri::App) {
    let app_handle = app.handle().clone();
    let heavy_recorder = services::HeavyCommandRecorder::start(
        app.state::<Arc<cc_panes_core::repository::HeavyCommandsRepository>>()
            .inner()
            .clone(),
        app.state::<Arc<SettingsService>>().inner().clone(),
    );
    let heavy_sampler = services::HeavyCommandSampler::start(
        heavy_recorder.clone(),
        app.state::<Arc<SettingsService>>().inner().clone(),
        app.state::<Arc<TerminalBackendState>>().inner().clone(),
        app_handle.clone(),
    );
    app.manage(heavy_recorder);
    app.manage(heavy_sampler);
}

/// TaskBinding 的终态不再依赖 WebView 的事件监听：窗口刷新、失焦或
/// 自愈期间也能持久化已派发任务的退出结果。session-killed 覆盖本地
/// kill 路径，terminal-exit 覆盖自然退出与 daemon 事件桥接路径。
fn record_terminal_exits(app: &tauri::App) {
    let app_handle = app.handle().clone();
    let tb_svc = app.state::<Arc<TaskBindingService>>();
    use tauri::Listener;
    let exit_service = tb_svc.inner().clone();
    app.listen(
        cc_panes_core::constants::events::TERMINAL_EXIT,
        move |event| {
            record_task_binding_terminal_exit(
                exit_service.clone(),
                event.payload(),
                cc_panes_core::constants::events::TERMINAL_EXIT,
            );
        },
    );
    // 会话结束回收它的端口预览隧道（docs/116 §B）。
    for event_name in [
        cc_panes_core::constants::events::TERMINAL_EXIT,
        cc_panes_core::constants::events::SESSION_KILLED,
    ] {
        let preview_service = app.state::<Arc<PortPreviewService>>().inner().clone();
        let preview_app = app_handle.clone();
        app.listen(event_name, move |event| {
            if let Ok(payload) =
                serde_json::from_str::<TerminalLifecycleEventPayload>(event.payload())
            {
                commands::release_port_previews_for_session(
                    &preview_app,
                    preview_service.clone(),
                    payload.session_id,
                );
            }
        });
    }
    let killed_service = tb_svc.inner().clone();
    app.listen(
        cc_panes_core::constants::events::SESSION_KILLED,
        move |event| {
            record_task_binding_terminal_exit(
                killed_service.clone(),
                event.payload(),
                cc_panes_core::constants::events::SESSION_KILLED,
            );
        },
    );
}

fn install_session_notifier(app: &tauri::App, history_watch_manager: Arc<HistoryWatchManager>) {
    let app_handle = app.handle().clone();
    let term_svc = app.state::<Arc<TerminalService>>();
    let notif_svc = app.state::<Arc<NotificationService>>();
    let settings_svc = app.state::<Arc<SettingsService>>();
    let launch_history_svc = app.state::<Arc<LaunchHistoryService>>();
    let ccchan_svc = app.state::<Arc<CCChanService>>();
    ccchan_svc.set_app_handle(app_handle.clone());
    let base_notifier: Arc<dyn cc_panes_core::events::SessionNotifier> =
        Arc::new(TauriSessionNotifier::new(
            app_handle.clone(),
            notif_svc.inner().clone(),
            settings_svc.inner().clone(),
            launch_history_svc.inner().clone(),
            history_watch_manager,
        ));
    let session_notifier: Arc<dyn cc_panes_core::events::SessionNotifier> = Arc::new(
        CcChanSessionNotifier::new(base_notifier, ccchan_svc.inner().clone()),
    );
    term_svc.set_notifier(session_notifier.clone());
    // daemon 模式下 PTY 在 daemon 进程，上面这个 notifier 永远不会被本地
    // TerminalService 调到。托管进 state，让 control link 收到 daemon 转发的
    // 副作用事件时复用同一实现（行为与本地 PTY 模式一致）。
    app.manage(session_notifier);
}

fn show_ccchan_on_startup(app: &tauri::App) {
    let app_handle = app.handle().clone();
    let ccchan_svc = app.state::<Arc<CCChanService>>();
    if ccchan_svc.settings().auto_start || ccchan_svc.settings().window_visible {
        if let Err(error) = ccchan_svc.show_window(&app_handle) {
            warn!("[ccchan] failed to show startup window: {}", error);
        } else if let Err(error) = ccchan_svc.set_window_visible(true) {
            warn!("[ccchan] failed to persist startup visibility: {}", error);
        }
    }
}

/// 确定性 resume id 绑定：监听 terminal-resume-id-detected
///
/// Claude 发号 / Codex OSC 标题捕获到的 resume id 经此落库并转发前端。
pub(super) fn bind_detected_resume_ids(app: &tauri::App) {
    use tauri::Listener;
    let app_handle = app.handle().clone();
    let lh_svc = app.state::<Arc<LaunchHistoryService>>().inner().clone();
    app.listen(
        cc_panes_core::constants::events::TERMINAL_RESUME_ID_DETECTED,
        move |event| match serde_json::from_str::<services::ResumeIdDetectedPayload>(
            event.payload(),
        ) {
            Ok(payload) => {
                let app_handle = app_handle.clone();
                let lh_svc = lh_svc.clone();
                tauri::async_runtime::spawn(services::bind_resume_id(app_handle, lh_svc, payload));
            }
            Err(error) => {
                warn!(error = %error, "terminal-resume-id-detected: invalid payload");
            }
        },
    );
}

/// 启动失败落库：监听 terminal-launch-warning 里的 nativeCliMissing
///
/// WSL 内没有原生 CLI 时 PTY 起了又立刻退出；不记成 failed 的话，预发的
/// resume id 留在 launch_history 里，重启恢复会把它当 resumed 去 `--resume`。
/// 其余 kind 只是给 WebView 的提示，这里不处理。
pub(super) fn record_launch_failures(app: &tauri::App) {
    use tauri::Listener;
    let app_handle = app.handle().clone();
    let lh_svc = app.state::<Arc<LaunchHistoryService>>().inner().clone();
    app.listen(
        cc_panes_core::constants::events::TERMINAL_LAUNCH_WARNING,
        move |event| {
            let Ok(raw) = serde_json::from_str::<serde_json::Value>(event.payload())
            else {
                return;
            };
            if !services::is_launch_failure_warning(&raw) {
                return;
            }
            match serde_json::from_value::<services::LaunchFailurePayload>(raw) {
                Ok(payload) => {
                    let app_handle = app_handle.clone();
                    let lh_svc = lh_svc.clone();
                    tauri::async_runtime::spawn(services::apply_launch_failure(
                        app_handle, lh_svc, payload,
                    ));
                }
                Err(error) => {
                    warn!(error = %error, "terminal-launch-warning: invalid nativeCliMissing payload");
                }
            }
        },
    );
}

/// 一次性补救历史遗留的 Codex 记录（resume_session_id 为 null）
///
/// 本修复前经 orchestrator 启动的 Codex 从未回填 resume id，导致旧会话 reload 不能恢复。
/// 用 marker 文件确保只跑一次；后台 spawn，不阻塞启动。
pub(super) fn rescue_codex_records(app: &tauri::App) {
    // v3：补救过程增加可观测日志，并且仅在无扫描/写库错误时写 marker。
    // v2 marker 可能由旧二进制写入，不能再作为本轮补救已成功的证据。
    let marker = app
        .state::<Arc<AppPaths>>()
        .runtime_dir()
        .join(".codex-null-rescued-v3");
    if !marker.exists() {
        let app_handle = app.handle().clone();
        let lh_svc = app.state::<Arc<LaunchHistoryService>>().inner().clone();
        tauri::async_runtime::spawn(async move {
            let summary = services::rescue_null_codex_records(app_handle, lh_svc).await;
            if summary.has_errors() {
                warn!(
                    checked = summary.checked,
                    rescued = summary.rescued,
                    detect_errors = summary.detect_errors,
                    update_errors = summary.update_errors,
                    list_failed = summary.list_failed,
                    "codex null rescue had errors; marker not written so next startup will retry"
                );
                return;
            }
            if let Some(parent) = marker.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&marker, "");
        });
    }
}
