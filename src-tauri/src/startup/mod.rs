//! 桌面应用启动：创建服务、注册插件与托管状态、执行 setup、退出清理。
//!
//! `run()` 留在 `lib.rs`，这里只放它用到的步骤。

mod boot_log;
mod content;
mod crash_log;
mod event_wiring;
mod exit_cleanup;
mod import_links;
mod navigation_guard;
mod orchestrator;
mod plugins;
mod services;
mod setup;
mod shortcuts;
mod terminal_daemon;
mod tray;

pub(crate) use boot_log::BootLog;
pub(crate) use exit_cleanup::ExitCleanup;
pub(crate) use services::create_services;

use crate::app_menu::with_macos_app_menu;
use crate::commands;
use crate::invoke_handler::invoke_handler;
use crate::window_events::handle_window_event;
use services::AppServices;
use setup::SetupContext;

/// 服务创建之前的进程级准备：panic 落盘与 PATH。
pub(crate) fn prepare_process(boot: &mut BootLog) {
    // 0. Panic hook — 将 panic 信息写入 crash.log（诊断兜底）
    crash_log::install_panic_hook();
    boot.mark("panic hook installed");

    // 0.5 macOS/Linux: 两层 PATH 加载（缓存 → well-known fallback，shell 全走后台）
    #[cfg(not(target_os = "windows"))]
    {
        crate::shell_path::load_full_path();
    }
    boot.mark("PATH loaded");
}

/// 组装 Tauri 应用；`build` 由调用方执行（context 宏必须在 crate 根展开一次）。
pub(crate) fn app_builder(mut boot: BootLog, services: AppServices) -> tauri::Builder<tauri::Wry> {
    boot.mark("building tauri app...");
    let log_level = services.core.log_level;
    let context = SetupContext::new(boot, &services);
    let builder = with_macos_app_menu(tauri::Builder::default());
    let builder = plugins::register_plugins(builder, log_level);
    services::manage_services(builder, services)
        .register_uri_scheme_protocol("ccplugin", |ctx, request| {
            commands::plugin_protocol(ctx.app_handle(), request.uri().path())
        })
        .setup(move |app| setup::setup_app(app, context))
        .on_window_event(handle_window_event)
        .invoke_handler(invoke_handler())
}
