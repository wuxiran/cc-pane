//! 通知卡片窗口的 macOS 部分：判断主窗口在不在当前桌面（Space）、把卡片固定在一个桌面、
//! 监听桌面切换。

use super::notify_popup_window::{self, MainDesktop, PopupDesktop};
use objc2_app_kit::{NSWindow, NSWindowCollectionBehavior as Behavior};
use std::sync::mpsc;
use std::time::Duration;
use tauri::{AppHandle, Manager, WebviewWindow};
use tracing::{info, warn};

/// 等主线程回答的上限；主线程卡住时按「就在当前桌面」处理，不让通知丢掉。
const MAIN_THREAD_TIMEOUT: Duration = Duration::from_secs(2);

/// 在主线程上读窗口状态。只能在非主线程调用（`sync_window` 跑在 spawn_blocking 里）。
fn query<T: Send + 'static>(
    window: &WebviewWindow,
    read: impl FnOnce(&NSWindow) -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    let asked = window.with_webview(move |webview| {
        // SAFETY: with_webview 在主线程回调，ns_window 在回调期间有效。
        let ns_window: &NSWindow = unsafe { &*webview.ns_window().cast() };
        let _ = tx.send(read(ns_window));
    });
    if let Err(error) = asked {
        warn!(%error, "notify-popup: cannot query a window's desktop");
        return None;
    }
    rx.recv_timeout(MAIN_THREAD_TIMEOUT).ok()
}

pub(super) fn main_desktop(app: &AppHandle) -> MainDesktop {
    let Some(window) = app.get_webview_window("main") else {
        return MainDesktop::Nowhere;
    };
    query(&window, |ns_window| {
        if !ns_window.isVisible() || ns_window.isMiniaturized() {
            MainDesktop::Nowhere
        } else if ns_window.isOnActiveSpace() {
            MainDesktop::Here
        } else {
            MainDesktop::Elsewhere
        }
    })
    .unwrap_or(MainDesktop::Here)
}

/// 问不到时当作就在眼前，不去动它。
pub(super) fn popup_desktop(window: &WebviewWindow) -> PopupDesktop {
    query(window, |ns_window| PopupDesktop {
        here: ns_window.isOnActiveSpace(),
        everywhere: ns_window
            .collectionBehavior()
            .contains(Behavior::CanJoinAllSpaces),
    })
    .unwrap_or(PopupDesktop {
        here: true,
        everywhere: false,
    })
}

/// 显示在所有桌面，或固定在当前桌面。不抢焦点。
///
/// 置顶窗口的默认 Space 行为是 transient，会跟着用户跨桌面浮动，所以固定时必须显式设成
/// managed。窗口已经在别的桌面时，先加入所有桌面再改回 managed，它就留在当前桌面。
/// `FullScreenAuxiliary` 让它能盖在全屏的主窗口上。`orderFrontRegardless` 不激活应用，
/// 也不成为 key window（`WebviewWindow::show()` 会）。
pub(super) fn place_and_show(window: &WebviewWindow, everywhere: bool) {
    let placed = window.with_webview(move |webview| {
        // SAFETY: with_webview 在主线程回调，ns_window 在回调期间有效。
        let ns_window: &NSWindow = unsafe { &*webview.ns_window().cast() };
        let common = Behavior::IgnoresCycle | Behavior::FullScreenAuxiliary;
        if everywhere || !ns_window.isOnActiveSpace() {
            ns_window.setCollectionBehavior(Behavior::CanJoinAllSpaces | common);
            ns_window.orderFrontRegardless();
        }
        if !everywhere {
            ns_window.setCollectionBehavior(Behavior::Managed | common);
            ns_window.orderFrontRegardless();
        }
    });
    if let Err(error) = placed {
        warn!(%error, "notify-popup: cannot place the card window; showing it as is");
        if let Err(error) = window.show() {
            warn!(%error, "notify-popup: show failed");
        }
    }
}

/// 监听桌面切换，应用存活期间一直有效。启动时调用一次。
pub fn install_space_observer(app: AppHandle) {
    use block2::RcBlock;
    use objc2_app_kit::{NSWorkspace, NSWorkspaceActiveSpaceDidChangeNotification};
    use objc2_foundation::NSNotification;

    let block = RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| {
        notify_popup_window::on_active_space_changed(&app);
    });
    // SAFETY: 通知名是系统常量；block 只持有 AppHandle（Send + Sync）。
    let observer = unsafe {
        NSWorkspace::sharedWorkspace()
            .notificationCenter()
            .addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceActiveSpaceDidChangeNotification),
                None,
                None,
                &block,
            )
    };
    // 与应用同寿命，从不注销。
    std::mem::forget(observer);
    info!("[boot] macOS: installed desktop switch observer for notification cards");
}
