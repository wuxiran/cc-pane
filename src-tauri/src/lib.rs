mod app_menu;
#[path = "commands/ccchan_commands.rs"]
mod ccchan_commands;
#[path = "services/ccchan_service.rs"]
mod ccchan_service;
mod commands;
pub mod constants;
pub mod emitter;
pub mod import;
mod invoke_handler;
mod login_launch;
#[cfg(target_os = "macos")]
mod macos_nav_monitor;
#[cfg(target_os = "macos")]
mod macos_window;
mod main_window_geometry;
mod main_window_visibility;
pub mod models;
pub mod pty;
pub mod repository;
mod screenshot_trigger;
pub mod services;
#[cfg(not(target_os = "windows"))]
mod shell_path;
mod startup;
pub mod utils;
mod webview_reliability;
mod window_events;

pub use screenshot_trigger::trigger_screenshot;
pub(crate) use screenshot_trigger::CAPTURING;
#[cfg(not(target_os = "windows"))]
pub(crate) use shell_path::{get_path_cache_file, sanitize_path_output};

// ============ 应用入口 ============

#[cfg_attr(mobile, tauri::mobile_entry_point)]
fn main_context() -> tauri::Context<tauri::Wry> {
    let mut context = tauri::generate_context!();
    commands::prepare_main_window_material(&mut context);
    login_launch::prepare_main_window(&mut context);
    context
}

pub fn run() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == services::background_startup::LOGIN_STARTUP_ARG)
    {
        if let Err(error) = services::background_boot::run() {
            eprintln!("CC-Panes login startup failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    let mut boot = startup::BootLog::start();
    startup::prepare_process(&mut boot);
    let services = startup::create_services(&mut boot);
    let cleanup = startup::ExitCleanup::new(&services);
    startup::app_builder(boot, services)
        .build(main_context())
        .expect("error while building tauri application")
        .run(move |app_handle, event| cleanup.handle_run_event(app_handle, event));
}
