//! 应用菜单，以及 macOS 上 Cmd+V 的拦截转发。

#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "macos")]
use tauri::{Emitter, Manager};
#[cfg(target_os = "macos")]
use tracing::{info, warn};

#[cfg(target_os = "macos")]
pub(crate) const APP_MENU_PASTE_ID: &str = "cc-panes-menu-paste";
#[cfg(target_os = "macos")]
const APP_MENU_PASTE_EVENT: &str = "cc-panes://menu-paste";
#[cfg(target_os = "macos")]
static MACOS_TERMINAL_FOCUSED: AtomicBool = AtomicBool::new(false);
#[cfg(target_os = "macos")]
#[derive(Clone, serde::Serialize)]
struct AppMenuPastePayload {
    source: &'static str,
}
#[cfg(target_os = "macos")]
thread_local! {
    static MACOS_PASTE_KEY_MONITOR: std::cell::RefCell<
        Option<objc2::rc::Retained<objc2::runtime::AnyObject>>,
    > = const { std::cell::RefCell::new(None) };
}

#[cfg(target_os = "macos")]
pub(crate) fn with_macos_app_menu<R: tauri::Runtime>(
    builder: tauri::Builder<R>,
) -> tauri::Builder<R> {
    use tauri::menu::{
        AboutMetadata, Menu, MenuItem, PredefinedMenuItem, Submenu, HELP_SUBMENU_ID,
        WINDOW_SUBMENU_ID,
    };

    builder
        .menu(|app| {
            let app_menu = Submenu::with_items(
                app,
                "CC-Panes",
                true,
                &[
                    &PredefinedMenuItem::about(
                        app,
                        Some("About CC-Panes"),
                        Some(AboutMetadata {
                            name: Some("CC-Panes".to_string()),
                            version: Some(env!("CARGO_PKG_VERSION").to_string()),
                            ..Default::default()
                        }),
                    )?,
                    &PredefinedMenuItem::separator(app)?,
                    &PredefinedMenuItem::hide(app, None)?,
                    &PredefinedMenuItem::hide_others(app, None)?,
                    &PredefinedMenuItem::show_all(app, None)?,
                    &PredefinedMenuItem::separator(app)?,
                    &PredefinedMenuItem::quit(app, None)?,
                ],
            )?;
            let edit_menu = Submenu::with_items(
                app,
                "Edit",
                true,
                &[
                    &PredefinedMenuItem::undo(app, None)?,
                    &PredefinedMenuItem::redo(app, None)?,
                    &PredefinedMenuItem::separator(app)?,
                    &PredefinedMenuItem::cut(app, None)?,
                    &PredefinedMenuItem::copy(app, None)?,
                    &MenuItem::with_id(app, APP_MENU_PASTE_ID, "Paste", true, None::<&str>)?,
                    &PredefinedMenuItem::select_all(app, None)?,
                ],
            )?;
            let window_menu = Submenu::with_id_and_items(
                app,
                WINDOW_SUBMENU_ID,
                "Window",
                true,
                &[
                    &PredefinedMenuItem::minimize(app, None)?,
                    &PredefinedMenuItem::maximize(app, None)?,
                    &PredefinedMenuItem::fullscreen(app, None)?,
                    &PredefinedMenuItem::separator(app)?,
                    &PredefinedMenuItem::bring_all_to_front(app, None)?,
                ],
            )?;
            window_menu.set_as_windows_menu_for_nsapp()?;
            let help_menu = Submenu::with_id_and_items(
                app,
                HELP_SUBMENU_ID,
                "Help",
                true,
                &[&PredefinedMenuItem::services(app, None)?],
            )?;
            help_menu.set_as_help_menu_for_nsapp()?;

            Menu::with_items(app, &[&app_menu, &edit_menu, &window_menu, &help_menu])
        })
        .on_menu_event(|app, event| {
            if event.id.as_ref() == APP_MENU_PASTE_ID {
                info!("[macos-app-menu] Paste menu event intercepted");
                let _ = app.emit(APP_MENU_PASTE_EVENT, AppMenuPastePayload { source: "menu" });
            }
        })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn with_macos_app_menu<R: tauri::Runtime>(
    builder: tauri::Builder<R>,
) -> tauri::Builder<R> {
    builder
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub(crate) fn set_macos_terminal_focused(focused: bool) {
    MACOS_TERMINAL_FOCUSED.store(focused, Ordering::SeqCst);
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub(crate) fn set_macos_terminal_focused(_focused: bool) {}

#[cfg(target_os = "macos")]
pub(crate) fn install_macos_paste_key_monitor(app: tauri::AppHandle) {
    use block2::RcBlock;
    use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventType};

    if MACOS_PASTE_KEY_MONITOR.with(|slot| slot.borrow().is_some()) {
        return;
    }

    let block = RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        let event_ref = unsafe { event.as_ref() };
        if event_ref.r#type() != NSEventType::KeyDown {
            return event.as_ptr();
        }

        let flags = event_ref.modifierFlags();
        let relevant_flags = flags & NSEventModifierFlags::DeviceIndependentFlagsMask;
        if relevant_flags != NSEventModifierFlags::Command {
            return event.as_ptr();
        }

        let is_v_key = event_ref
            .charactersIgnoringModifiers()
            .as_deref()
            .map(|characters| characters.to_string().eq_ignore_ascii_case("v"))
            .unwrap_or(false)
            || event_ref.keyCode() == 9;
        if !is_v_key {
            return event.as_ptr();
        }

        if !MACOS_TERMINAL_FOCUSED.load(Ordering::SeqCst) {
            return event.as_ptr();
        }

        let Some(window) = app.get_webview_window("main") else {
            return event.as_ptr();
        };
        if !window.is_focused().unwrap_or(false) {
            return event.as_ptr();
        }

        info!("[macos-paste-key-monitor] Cmd+V intercepted; emitting app paste event");
        let _ = app.emit(
            APP_MENU_PASTE_EVENT,
            AppMenuPastePayload {
                source: "native-key-monitor",
            },
        );
        std::ptr::null_mut()
    });

    let monitor = unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &block)
    };
    match monitor {
        Some(monitor) => {
            MACOS_PASTE_KEY_MONITOR.with(|slot| {
                *slot.borrow_mut() = Some(monitor);
            });
            info!("[boot] macOS: installed Cmd+V native paste key monitor");
        }
        None => {
            warn!("[boot] macOS: failed to install Cmd+V native paste key monitor");
        }
    }
}
