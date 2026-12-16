//! `BrowserControl` 端口的 Tauri 实现（docs/123 S6 第三片从 `browser_control.rs` 拆出）：
//! [`TauriBrowserControl`] 只持有 `AppHandle`，`BrowserTabManager` 每次调用时从 Tauri state 取。
//! 端口 trait 本身宿主无关，留在 `browser_control.rs`。
use super::*;
use crate::services::{BrowserDomSnapshot, BrowserTabInfo};
use crate::utils::AppResult;
use std::path::{Path, PathBuf};

/// 生产实现：只持有 `AppHandle`，`BrowserTabManager` 每次调用时从 Tauri state 取。
pub(super) struct TauriBrowserControl {
    app_handle: AppHandle,
}

impl TauriBrowserControl {
    pub(super) fn new(app_handle: AppHandle) -> Self {
        Self { app_handle }
    }

    fn manager(&self) -> Arc<BrowserTabManager> {
        Arc::clone(self.app_handle.state::<Arc<BrowserTabManager>>().inner())
    }
}

impl BrowserControl for TauriBrowserControl {
    fn contains(&self, tab_id: &str) -> bool {
        self.manager().contains(tab_id)
    }

    fn ensure_background(&self, tab_id: &str, url: &str) -> AppResult<bool> {
        self.manager()
            .ensure_background(&self.app_handle, tab_id, url)
    }

    fn navigate(&self, tab_id: &str, url: &str) -> AppResult<()> {
        self.manager().navigate(&self.app_handle, tab_id, url)
    }

    fn evaluate<'a>(&'a self, tab_id: &'a str, script: &'a str) -> BrowserFuture<'a, String> {
        Box::pin(async move {
            self.manager()
                .evaluate(&self.app_handle, tab_id, script)
                .await
        })
    }

    fn screenshot<'a>(
        &'a self,
        tab_id: &'a str,
        screenshots_dir: &'a Path,
    ) -> BrowserFuture<'a, PathBuf> {
        Box::pin(async move {
            self.manager()
                .screenshot(&self.app_handle, tab_id, screenshots_dir)
                .await
        })
    }

    fn click<'a>(&'a self, tab_id: &'a str, x: f64, y: f64) -> BrowserFuture<'a, ()> {
        Box::pin(async move { self.manager().click(&self.app_handle, tab_id, x, y).await })
    }

    fn list_tabs(&self) -> AppResult<Vec<BrowserTabInfo>> {
        self.manager().list_tabs(&self.app_handle)
    }

    fn snapshot<'a>(&'a self, tab_id: &'a str) -> BrowserFuture<'a, BrowserDomSnapshot> {
        Box::pin(async move { self.manager().snapshot(&self.app_handle, tab_id).await })
    }

    fn click_element<'a>(
        &'a self,
        tab_id: &'a str,
        page_token: &'a str,
        element_id: u32,
    ) -> BrowserFuture<'a, ()> {
        Box::pin(async move {
            self.manager()
                .click_element(&self.app_handle, tab_id, page_token, element_id)
                .await
        })
    }

    fn fill<'a>(
        &'a self,
        tab_id: &'a str,
        page_token: &'a str,
        element_id: u32,
        text: &'a str,
    ) -> BrowserFuture<'a, ()> {
        Box::pin(async move {
            self.manager()
                .fill(&self.app_handle, tab_id, page_token, element_id, text)
                .await
        })
    }

    fn press_key<'a>(
        &'a self,
        tab_id: &'a str,
        page_token: &'a str,
        key: &'a str,
    ) -> BrowserFuture<'a, ()> {
        Box::pin(async move {
            self.manager()
                .press_key(&self.app_handle, tab_id, page_token, key)
                .await
        })
    }

    fn scroll<'a>(
        &'a self,
        tab_id: &'a str,
        page_token: &'a str,
        delta_x: f64,
        delta_y: f64,
    ) -> BrowserFuture<'a, ()> {
        Box::pin(async move {
            self.manager()
                .scroll(&self.app_handle, tab_id, page_token, delta_x, delta_y)
                .await
        })
    }

    fn close(&self, tab_id: &str) -> AppResult<()> {
        self.manager().close(&self.app_handle, tab_id)
    }
}

/// 2.5 特征测试：只钉**编排层契约**——宽限期多长、多久探测一次、过期后对同一 tabId + URL
/// 调一次 `ensure_background`、按它的结果报 Frontend / Background / 错误，以及工具层把前端
/// 应答里的实际 tabId 交给端口。原生 webview 是否真的就绪由 `BrowserTabManager` 负责，
/// 假实现证明不了，需要集成测试覆盖。
#[cfg(test)]
#[path = "tauri_browser_control_tests.rs"]
mod tests;
