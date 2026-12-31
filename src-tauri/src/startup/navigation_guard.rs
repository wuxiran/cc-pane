//! 主窗口只许停在应用自己的页面上。界面里混进外链（模型写的图、Markdown）时，点一下就会把
//! 整个应用换成外站，未保存的内容全丢，也能被用来伪造界面。外链由前端交给系统浏览器打开。

use tauri::{plugin::TauriPlugin, Manager, Url, Wry};

pub(super) fn plugin() -> TauriPlugin<Wry> {
    tauri::plugin::Builder::new("navigation-guard")
        .on_navigation(|webview, url| {
            // 内置浏览器是主窗口里的子 webview，标签不同，不受限。
            if webview.label() != "main" {
                return true;
            }
            let config = webview.app_handle().config();
            let dev_url = config.build.dev_url.as_ref().filter(|_| tauri::is_dev());
            let allowed = is_app_url(url, dev_url);
            if !allowed {
                tracing::warn!(
                    scheme = url.scheme(),
                    host = url.host_str().unwrap_or_default(),
                    "blocked the main window from leaving the app"
                );
            }
            allowed
        })
        .build()
}

/// macOS / Linux 上 iframe 的加载也会走到这里：AI 面板和聊天预览是 `about:srcdoc`。
fn is_app_url(url: &Url, dev_url: Option<&Url>) -> bool {
    match url.scheme() {
        "tauri" | "ccplugin" | "about" | "blob" => true,
        // Windows 的自定义协议以 http(s)://<协议名>.localhost 出现。
        "http" | "https" => {
            matches!(
                url.host_str(),
                Some("tauri.localhost" | "ccplugin.localhost")
            ) || dev_url.is_some_and(|dev| dev.origin() == url.origin())
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "navigation_guard_tests.rs"]
mod tests;
