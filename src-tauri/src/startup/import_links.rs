//! `ccpanes://` 一键导入链接：二次启动、系统回调与冷启动三条入口。

/// 解析 `ccpanes://` 一键导入链接。返回是否命中导入链接。
///
/// `defer`：
/// - `true`（**冷启动**，setup 扫首进程 argv，此时前端未挂载）→ **只暂存 pending**，前端挂载后
///   调 `take_pending_import` 补领；不 emit（没人听）。
/// - `false`（**热态**，single-instance argv / macOS on_open_url，前端已在听）→ **只 emit**，
///   不写 pending —— 否则热态请求也留在 pending，WebView/组件重载后会重放已处理过的旧请求。
fn handle_import_url(app: &tauri::AppHandle, url: &str, defer: bool) -> bool {
    use tauri::{Emitter, Manager};
    if !crate::import::is_import_url(url) {
        return false;
    }
    // 唤醒主窗口（固定 "main"，不误聚焦 ccchan/popup）。
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
    match crate::import::parse_import_url(url) {
        Ok(req) => {
            // 脱敏：只记资源类型，绝不打印含 apiKey/env 的完整 URL。
            let kind = crate::import::request_kind(&req);
            log::info!("[import] received (defer={defer}): resource={kind}");
            if defer {
                app.state::<crate::import::PendingImportStore>().set(req);
            } else {
                let _ = app.emit_to("main", "ccpanes-import", &req);
            }
        }
        Err(e) => {
            // 热态直接弹错误 toast；冷启动无监听器，只记日志（罕见的畸形冷启动链接丢提示可接受）。
            if !defer {
                let _ = app.emit_to("main", "ccpanes-import-error", e.clone());
            }
            log::warn!("[import] parse failed (defer={defer}): {e}");
        }
    }
    true
}

/// 已有实例在跑时又启动了一次：处理带来的导入链接，否则唤醒主窗口。
pub(super) fn handle_second_launch(app: &tauri::AppHandle, argv: Vec<String>) {
    use tauri::Manager;
    // 脱敏：argv 可能含 ccpanes:// 导入链接（内嵌 apiKey），不整体打印。
    log::info!(
        "[single-instance] second launch blocked ({} args)",
        argv.len()
    );
    // deep-link 在 Windows/Linux 通过第二次启动的 argv 传入 ccpanes:// URL。
    let mut handled = false;
    for arg in &argv {
        if handle_import_url(app, arg, false) {
            handled = true;
        }
    }
    if !handled {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
    }
}

/// deep-link：运行时注册 scheme + 监听 macOS/Linux 的 on_open_url
pub(super) fn listen_for_import_urls(app: &tauri::App) {
    use tauri_plugin_deep_link::DeepLinkExt;
    // dev 构建注册 ccpanes-dev（release 由安装包声明的 ccpanes 生效）。
    #[cfg(debug_assertions)]
    if app.config().identifier == "com.ccpanes.dev" {
        if let Err(e) = app.deep_link().register("ccpanes-dev") {
            log::warn!("[import] register ccpanes-dev scheme failed: {e}");
        }
    }
    let handle = app.handle().clone();
    app.deep_link().on_open_url(move |event| {
        for url in event.urls() {
            handle_import_url(&handle, url.as_str(), false);
        }
    });
}

/// 冷启动（应用原本关着）：Windows/Linux 下点击链接会以首进程 argv 传入 URL，
/// 此时前端未挂载，事件会丢——这里在启动时扫一遍 argv 存进 PendingImportStore，
/// 前端挂载后调 take_pending_import 补领。
pub(super) fn collect_cold_start_urls(app: &tauri::App) {
    let handle = app.handle().clone();
    for arg in std::env::args().skip(1) {
        handle_import_url(&handle, &arg, true);
    }
}
