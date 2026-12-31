//! 读网页标签的当前地址。
//!
//! **不要直接用 `Webview::url()`**：网页一次都没加载成功时（地址打不开、超时），WKWebView 的
//! `URL` 是 nil，而 wry 在主线程上对它 `unwrap()`，整个主窗口会跟着崩掉。
use super::BrowserPageState;
use std::sync::Mutex;
use tauri::Webview;

/// 主线程忙时不无限等。
#[cfg(target_os = "macos")]
const WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// webview 此刻的地址；还没有页面、或问不到时为 None。
#[cfg(target_os = "macos")]
pub(super) fn current(view: &Webview) -> Option<String> {
    use objc2_web_kit::WKWebView;
    let (sender, receiver) = std::sync::mpsc::channel();
    // 在主线程上调用时闭包当场执行，别的线程上由主线程执行后送回来。
    view.with_webview(move |platform| {
        // SAFETY: Tauri 在回调期间持有这个 WKWebView；指针不带出闭包。
        let url = unsafe { platform.inner().cast::<WKWebView>().as_ref() }.and_then(url_of);
        let _ = sender.send(url);
    })
    .ok()?;
    receiver.recv_timeout(WAIT).ok().flatten()
}

#[cfg(target_os = "macos")]
fn url_of(view: &objc2_web_kit::WKWebView) -> Option<String> {
    // SAFETY: 只在主线程的 webview 回调里调用；两个属性都可能是 nil。
    unsafe { view.URL() }
        .and_then(|url| url.absoluteString())
        .map(|url| url.to_string())
}

#[cfg(not(target_os = "macos"))]
#[allow(clippy::disallowed_methods)]
pub(super) fn current(view: &Webview) -> Option<String> {
    view.url().ok().map(|url| url.to_string())
}

/// 给界面 / 工具看的地址：webview 说不出来时用最近一次要去的地址。
pub(super) fn shown(view: &Webview, page: &Mutex<BrowserPageState>) -> String {
    or_requested(current(view), page)
}

fn or_requested(current: Option<String>, page: &Mutex<BrowserPageState>) -> String {
    current.unwrap_or_else(|| {
        page.lock()
            .map(|page| page.address.clone())
            .unwrap_or_default()
    })
}

pub(super) fn host(url: &str) -> String {
    tauri::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| "Browser".into())
}

#[cfg(test)]
#[path = "address_tests.rs"]
mod tests;
