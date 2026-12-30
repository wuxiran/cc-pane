//! 通知卡片窗口的 macOS 部分：判断主窗口在不在当前桌面（Space）、把卡片固定在一个桌面、
//! 监听桌面切换。

use super::notify_popup_window;
use std::sync::mpsc;
use std::time::Duration;
use tauri::{AppHandle, Manager, WebviewWindow};
use tracing::{info, warn};

/// 等主线程回答的上限；主线程卡住时按「就在当前桌面」处理，不让通知丢掉。
const MAIN_THREAD_TIMEOUT: Duration = Duration::from_secs(2);

/// 主窗口显示着、但在另一个桌面上。隐藏（收进托盘）或最小化时返回 false。
/// 只能在非主线程调用（`sync_window` 跑在 spawn_blocking 里）。
pub(super) fn main_on_other_space(app: &AppHandle) -> bool {
    let Some(window) = app.get_webview_window("main") else {
        return false;
    };
    let (tx, rx) = mpsc::channel();
    let asked = window.with_webview(move |webview| {
        // SAFETY: with_webview 在主线程回调，ns_window 在回调期间有效。
        let ns_window: &objc2_app_kit::NSWindow = unsafe { &*webview.ns_window().cast() };
        let shown = ns_window.isVisible() && !ns_window.isMiniaturized();
        let _ = tx.send(shown && !ns_window.isOnActiveSpace());
    });
    if let Err(error) = asked {
        warn!(%error, "notify-popup: cannot query the main window's desktop");
        return false;
    }
    rx.recv_timeout(MAIN_THREAD_TIMEOUT).unwrap_or(false)
}

/// 把窗口固定在当前桌面并显示，不抢焦点。
///
/// 置顶窗口的默认 Space 行为是 transient，会跟着用户跨桌面浮动，所以必须显式设成 managed。
/// `FullScreenAuxiliary` 让它能盖在全屏的主窗口上。`orderFrontRegardless` 不激活应用，
/// 也不成为 key window（`WebviewWindow::show()` 会）。
pub(super) fn pin_to_space_and_show(window: &WebviewWindow) {
    let pinned = window.with_webview(|webview| {
        use objc2_app_kit::{NSWindow, NSWindowCollectionBehavior as Behavior};
        // SAFETY: with_webview 在主线程回调，ns_window 在回调期间有效。
        let ns_window: &NSWindow = unsafe { &*webview.ns_window().cast() };
        ns_window.setCollectionBehavior(
            Behavior::Managed | Behavior::IgnoresCycle | Behavior::FullScreenAuxiliary,
        );
        ns_window.orderFrontRegardless();
    });
    if let Err(error) = pinned {
        warn!(%error, "notify-popup: cannot pin the card window; showing it as is");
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
