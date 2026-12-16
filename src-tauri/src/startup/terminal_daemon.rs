//! 终端 daemon 的接入，以及依赖它的重负载门禁与 Web 访问。

use crate::services::{
    self, OrchestratorService, SessionRestoreService, SettingsService, TerminalBackendKind,
    TerminalBackendState, TerminalDaemonControlLink, TerminalDaemonLifecycle, WebAccessLifecycle,
};
use crate::utils::AppPaths;
use std::sync::Arc;
use tauri::Manager;
use tracing::{info, warn};

/// W8 重负载门禁状态：orchestrator 启动时取走挂到 /api/heavy-jobs。
/// 首次 control hello 之前就要就绪，供桌面私有监听与公开监听共用。
pub(super) fn install_heavy_job_gate(
    app: &tauri::App,
    tauri_emitter: &Arc<dyn cc_panes_core::events::EventEmitter>,
) {
    let backend = app.state::<Arc<TerminalBackendState>>().inner().clone();
    let ledger = app
        .state::<Arc<cc_panes_core::repository::HeavyCommandsRepository>>()
        .inner()
        .clone();
    let heavy_env = services::AppHeavyJobEnvironment::new(
        app.state::<Arc<SettingsService>>().inner().clone(),
        Arc::new(move || backend.backend()),
        Arc::new(move || Some(ledger.clone())),
        tauri_emitter.clone(),
    );
    let token = app.state::<Arc<OrchestratorService>>().shared_token();
    app.manage(Arc::new(services::HeavyJobGateState::new(
        token,
        Arc::new(heavy_env),
    )));
}

/// terminal daemon lifecycle（设置开关或 env 覆盖）
pub(super) fn connect_terminal_daemon(app: &tauri::App) {
    let daemon_control_link = Arc::new(TerminalDaemonControlLink::new(app.handle().clone()));
    app.manage(daemon_control_link.clone());

    let boot_settings = app.state::<Arc<SettingsService>>().get_settings();
    let daemon_enabled_by_settings = boot_settings.terminal.daemon_enabled;
    // route B S8a：拉起 daemon 时的宿主参数取自这份启动快照（默认 `desktop` 为空）。
    TerminalDaemonLifecycle::snapshot_orchestrator_host_args(&boot_settings.orchestrator);
    if TerminalDaemonLifecycle::enabled_from_env() || daemon_enabled_by_settings {
        let backend_state = app.state::<Arc<TerminalBackendState>>();
        if backend_state.kind() != TerminalBackendKind::Daemon {
            let paths = app.state::<Arc<AppPaths>>();
            let resource_dir = app.path().resource_dir().ok();
            let config_path = app
                .state::<Arc<SettingsService>>()
                .config_path()
                .to_path_buf();
            match TerminalDaemonLifecycle::connect_or_start(
                paths.inner().as_ref(),
                resource_dir.as_deref(),
                &config_path,
            ) {
                Ok(client) => {
                    backend_state.try_enable_daemon(client);
                    info!("[boot] terminal daemon backend enabled");
                }
                Err(error) => {
                    warn!(
                        error = %error,
                        "[boot] terminal daemon unavailable; keeping in-process terminal backend"
                    );
                }
            }
        }
    }
    // daemon 模式（含 env 直连与刚启用两种路径）挂桌面控制链路，
    // 供 daemon 统计桌面客户端数、前端孤儿对账做多实例 fail-closed
    if let Some(client) = app.state::<Arc<TerminalBackendState>>().daemon_client() {
        daemon_control_link.replace_client(client);
    }
}

/// 出生凭证存量回填
///
/// 历史上 orchestrator 的 launch_task 路径从不写凭证，这些会话（实测绝大多数
/// 是 wsl/codex worker）在重启后被 identity-mismatch 永久拦下。daemon 就绪后
/// 做一次性回填：对「有观测行但无凭证行」的会话向 daemon 反查并补写。
/// 幂等；死会话查不到凭证，跳过。失败只 warn，不阻塞启动。
pub(super) fn backfill_session_provenance(app: &tauri::App) {
    let backend_state = app.state::<Arc<TerminalBackendState>>().inner().clone();
    let restore_svc = app.state::<Arc<SessionRestoreService>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        match cc_panes_core::services::backfill_missing_provenance(
            backend_state.backend().as_ref(),
            restore_svc.as_ref(),
        ) {
            Ok(report) if report.missing > 0 => {
                info!(
                    missing = report.missing,
                    backfilled = report.backfilled,
                    skipped_dead = report.skipped_dead,
                    failed = report.failed,
                    "[boot] terminal session provenance backfill done"
                );
            }
            Ok(_) => {}
            Err(error) => {
                warn!(error = %error, "[boot] terminal session provenance backfill failed");
            }
        }
    });
}

/// Web 端访问服务 lifecycle
pub(super) fn attach_web_access(app: &tauri::App) {
    let settings_svc = app.state::<Arc<SettingsService>>();
    let all_settings = settings_svc.get_settings();
    let settings = all_settings.web_access;
    let web_access = app.state::<Arc<WebAccessLifecycle>>();
    let paths = app.state::<Arc<AppPaths>>();
    let resource_dir = app.path().resource_dir().ok();
    match web_access.attach(
        paths.inner().as_ref(),
        resource_dir.as_deref(),
        &settings,
        all_settings.terminal.daemon_enabled,
    ) {
        Ok(status) => {
            info!(
                url = %status.url,
                running = status.running,
                enabled = status.enabled,
                "Web access lifecycle initialized"
            );
            if settings.auto_open && status.running {
                use tauri_plugin_opener::OpenerExt;
                if let Err(error) = app.opener().open_url(status.url, None::<&str>) {
                    warn!(error = %error, "failed to auto-open Web access URL");
                }
            }
        }
        Err(error) => {
            warn!(error = %error, "Web access lifecycle failed to start");
        }
    }
}
