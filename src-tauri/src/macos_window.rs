//! macOS 主窗口：原生标题栏样式与键盘焦点修复。

use crate::app_menu::install_macos_paste_key_monitor;
use crate::macos_nav_monitor::install_macos_nav_monitor;
use tauri::Manager;
use tracing::info;

/// macOS: 强制将 WKWebView 设为 NSWindow 的 firstResponder
/// 修复无边框窗口（decorations: false）下键盘输入失效的问题
#[cfg(target_os = "macos")]
pub(crate) fn force_webview_focus(window: &tauri::WebviewWindow) {
    // 层 1: JS eval 强制 document 获焦（同步，不依赖 with_webview 回调时序）
    let _ = window.eval("setTimeout(() => document.documentElement.focus(), 50)");

    // 层 2: 原生 ObjC（异步，通过事件循环）
    let _ = window.with_webview(|webview| unsafe {
        use objc2::runtime::NSObjectProtocol;
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSApplication, NSWindow};
        use objc2_web_kit::WKWebView;

        let wk_webview: &WKWebView = &*webview.inner().cast();
        let ns_window: &NSWindow = &*webview.ns_window().cast();

        // with_webview 回调应在主线程执行；万一不是，跳过原生焦点修复
        // 而不是 panic（层 1 的 JS eval 仍然生效）
        let Some(mtm) = MainThreadMarker::new() else {
            eprintln!("[macos-focus] with_webview callback not on main thread; skip native focus");
            return;
        };

        // 确保 app 激活 + 窗口为 key window。
        // `-[NSApplication activate]`（无参）是 macOS 14+ 才有的 API，而
        // minimumSystemVersion 声明 10.15；objc2 是运行时消息派发、没有编译期
        // 可用性门禁，老系统直接 unrecognized selector 崩进程——必须运行时探测。
        let app = NSApplication::sharedApplication(mtm);
        // 开机自启的头几秒不激活、不置前（见 login_launch）：启动时迟到的焦点事件不能把
        // 应用抢回最前。用户自己点窗口时系统已经激活了应用，下面的 firstResponder 照设。
        if !crate::login_launch::settling() {
            if app.respondsToSelector(objc2::sel!(activate)) {
                app.activate();
            } else {
                #[allow(deprecated)]
                app.activateIgnoringOtherApps(true);
            }
            ns_window.makeKeyAndOrderFront(None);
        }

        // 设置 firstResponder
        let ok = ns_window.makeFirstResponder(Some(wk_webview));
        eprintln!("[macos-focus] with_webview callback executed, makeFirstResponder={ok}");
    });
}

/// macOS: 运行时设置 titlebar overlay 样式
///
/// config 保持 decorations: false（Windows 兼容），macOS 在此通过 NSWindow API
/// 设置透明标题栏 + fullSizeContentView，等效于 titleBarStyle: Overlay
#[cfg(target_os = "macos")]
pub(crate) fn configure_titlebar_overlay(app: &tauri::App) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.with_webview(|webview| unsafe {
            use objc2_app_kit::{
                NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask, NSWindowTitleVisibility,
            };

            let ns_window: &NSWindow = &*webview.ns_window().cast();

            // 1. 添加 decorations（标题栏 + 红绿灯按钮）
            let mut mask = ns_window.styleMask();
            mask.insert(NSWindowStyleMask::Titled);
            mask.insert(NSWindowStyleMask::Closable);
            mask.insert(NSWindowStyleMask::Miniaturizable);
            mask.insert(NSWindowStyleMask::Resizable);
            mask.insert(NSWindowStyleMask::FullSizeContentView);
            ns_window.setStyleMask(mask);

            // 2. 允许绿色按钮和系统 Window 菜单进入原生 macOS 全屏
            let mut behavior = ns_window.collectionBehavior();
            behavior.insert(NSWindowCollectionBehavior::FullScreenPrimary);
            ns_window.setCollectionBehavior(behavior);

            // 3. 标题栏透明 + 隐藏标题文字
            ns_window.setTitlebarAppearsTransparent(true);
            ns_window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        });
        info!("[boot] macOS: configured titlebar overlay via NSWindow API");

        install_macos_paste_key_monitor(app.handle().clone());
        install_macos_nav_monitor(app.handle().clone());
        crate::services::notify_popup_macos::install_space_observer(app.handle().clone());

        force_webview_focus(&window);
        info!("[boot] macOS: forced WKWebView as firstResponder");
    }
}

/// tao 在启动完成时会把应用激活到最前，早于 setup，也没有开关；开机自启时把焦点还回去。
#[cfg(target_os = "macos")]
pub(crate) fn give_focus_back() {
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        objc2_app_kit::NSApplication::sharedApplication(mtm).deactivate();
    }
}
