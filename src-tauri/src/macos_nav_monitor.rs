//! macOS：鼠标侧键 / 三指轻扫 → 前端前进 / 后退。
//!
//! WKWebView 不一定把鼠标第 4 / 5 键（buttonNumber 3 / 4）交给 DOM，罗技 Options+ 之类的驱动
//! 也可能把侧键改成轻扫事件。这里用 NSEvent 本地监听接住它们，发事件给主窗口前端，
//! 并吞掉原事件，避免 DOM 那条路再触发一次（前端另有 150ms 同向去重兜底）。

use tauri::{Emitter, Manager};
use tracing::{info, warn};

const NAV_BACK_EVENT: &str = "cc-panes://nav-back";
const NAV_FORWARD_EVENT: &str = "cc-panes://nav-forward";

thread_local! {
    static MACOS_NAV_MONITOR: std::cell::RefCell<
        Option<objc2::rc::Retained<objc2::runtime::AnyObject>>,
    > = const { std::cell::RefCell::new(None) };
}

pub(crate) fn install_macos_nav_monitor(app: tauri::AppHandle) {
    use block2::RcBlock;
    use objc2_app_kit::{NSEvent, NSEventMask, NSEventType};

    if MACOS_NAV_MONITOR.with(|slot| slot.borrow().is_some()) {
        return;
    }

    let block = RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        let event_ref = unsafe { event.as_ref() };
        let target = match event_ref.r#type() {
            NSEventType::OtherMouseUp => match event_ref.buttonNumber() {
                3 => NAV_BACK_EVENT,
                4 => NAV_FORWARD_EVENT,
                _ => return event.as_ptr(),
            },
            // 与 Safari 一致：deltaX > 0 后退，< 0 前进；纵向轻扫不管。
            NSEventType::Swipe => {
                let dx = event_ref.deltaX();
                if dx > 0.0 {
                    NAV_BACK_EVENT
                } else if dx < 0.0 {
                    NAV_FORWARD_EVENT
                } else {
                    return event.as_ptr();
                }
            }
            _ => return event.as_ptr(),
        };

        let Some(window) = app.get_webview_window("main") else {
            return event.as_ptr();
        };
        if !window.is_focused().unwrap_or(false) {
            return event.as_ptr();
        }

        let _ = window.emit(target, ());
        std::ptr::null_mut()
    });

    let mask = NSEventMask::OtherMouseUp | NSEventMask::Swipe;
    let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) };
    match monitor {
        Some(monitor) => {
            MACOS_NAV_MONITOR.with(|slot| {
                *slot.borrow_mut() = Some(monitor);
            });
            info!("[boot] macOS: installed mouse side-button navigation monitor");
        }
        None => {
            warn!("[boot] macOS: failed to install mouse side-button navigation monitor");
        }
    }
}
