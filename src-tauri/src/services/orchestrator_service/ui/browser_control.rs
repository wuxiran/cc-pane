//! 阶段 2.5：`BrowserControl` 端口。
//!
//! `browser_tools.rs` 的 MCP 工具原先每次都 `app_handle.state::<Arc<BrowserTabManager>>()`
//! 取管理器，再把 `&AppHandle` 传给它的每个方法。端口把「取管理器 + 带句柄调用」收成一处，
//! 方法与 `BrowserTabManager` 一一对应、错误类型不变（`AppResult`），工具层的结果文本因此不变。
//! 管理器在每次调用时才解析（与原来一样惰性），不在 `start()` 时一次性取值。
use super::*;
use crate::services::{BrowserDomSnapshot, BrowserTabInfo};
use crate::utils::AppResult;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

pub(super) type BrowserFuture<'a, T> = Pin<Box<dyn Future<Output = AppResult<T>> + Send + 'a>>;

pub(super) trait BrowserControl: Send + Sync {
    /// 该标签的原生 webview 是否已存在（前端或后端建的都算）。
    fn contains(&self, tab_id: &str) -> bool;
    /// 阻塞调用：按隐藏状态补建 webview。`Ok(true)` = 本次由后端新建，`Ok(false)` = 已存在。
    fn ensure_background(&self, tab_id: &str, url: &str) -> AppResult<bool>;
    fn navigate(&self, tab_id: &str, url: &str) -> AppResult<()>;
    fn evaluate<'a>(&'a self, tab_id: &'a str, script: &'a str) -> BrowserFuture<'a, String>;
    fn screenshot<'a>(
        &'a self,
        tab_id: &'a str,
        screenshots_dir: &'a Path,
    ) -> BrowserFuture<'a, PathBuf>;
    fn click<'a>(&'a self, tab_id: &'a str, x: f64, y: f64) -> BrowserFuture<'a, ()>;
    fn list_tabs(&self) -> AppResult<Vec<BrowserTabInfo>>;
    fn snapshot<'a>(&'a self, tab_id: &'a str) -> BrowserFuture<'a, BrowserDomSnapshot>;
    fn click_element<'a>(
        &'a self,
        tab_id: &'a str,
        page_token: &'a str,
        element_id: u32,
    ) -> BrowserFuture<'a, ()>;
    fn fill<'a>(
        &'a self,
        tab_id: &'a str,
        page_token: &'a str,
        element_id: u32,
        text: &'a str,
    ) -> BrowserFuture<'a, ()>;
    fn press_key<'a>(
        &'a self,
        tab_id: &'a str,
        page_token: &'a str,
        key: &'a str,
    ) -> BrowserFuture<'a, ()>;
    fn scroll<'a>(
        &'a self,
        tab_id: &'a str,
        page_token: &'a str,
        delta_x: f64,
        delta_y: f64,
    ) -> BrowserFuture<'a, ()>;
    /// 只关原生视图；前端标签同步（emit）不归这个端口。
    fn close(&self, tab_id: &str) -> AppResult<()>;
}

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

/// 2.5 特征测试：`ensure_browser_webview` 返回 Ok 必须代表 webview 已就绪——
/// 要么前端在宽限期内建好，要么宽限期过后由后端补建成功；只有标签记录不算。
#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::AppError;

    const URL: &str = "http://localhost:3000/";

    /// 前端在第 `ready_after` 次探测时建好 webview（`None` = 从不）；
    /// 后端补建按 `ensure_result` 返回，`Ok(true)` 时视为已建好。
    struct FakeBrowser {
        ready_after: Option<usize>,
        ensure_result: Mutex<Option<AppResult<bool>>>,
        contains_calls: Mutex<Vec<String>>,
        ensure_calls: Mutex<Vec<(String, String)>>,
        backend_created: Mutex<Vec<String>>,
    }

    impl FakeBrowser {
        fn new(ready_after: Option<usize>, ensure_result: AppResult<bool>) -> Arc<Self> {
            Arc::new(Self {
                ready_after,
                ensure_result: Mutex::new(Some(ensure_result)),
                contains_calls: Mutex::new(Vec::new()),
                ensure_calls: Mutex::new(Vec::new()),
                backend_created: Mutex::new(Vec::new()),
            })
        }

        fn contains_calls(&self) -> Vec<String> {
            self.contains_calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }

        fn ensure_calls(&self) -> Vec<(String, String)> {
            self.ensure_calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }
    }

    impl BrowserControl for FakeBrowser {
        fn contains(&self, tab_id: &str) -> bool {
            let mut calls = self
                .contains_calls
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            calls.push(tab_id.to_string());
            let frontend_ready = self.ready_after.is_some_and(|n| calls.len() >= n);
            drop(calls);
            frontend_ready
                || self
                    .backend_created
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .any(|id| id == tab_id)
        }

        fn ensure_background(&self, tab_id: &str, url: &str) -> AppResult<bool> {
            self.ensure_calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((tab_id.to_string(), url.to_string()));
            let result = self
                .ensure_result
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .expect("ensure_background called once");
            if matches!(result, Ok(true)) {
                self.backend_created
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(tab_id.to_string());
            }
            result
        }

        fn navigate(&self, _tab_id: &str, _url: &str) -> AppResult<()> {
            unreachable!("not used by ensure_browser_webview")
        }
        fn evaluate<'a>(&'a self, _tab_id: &'a str, _script: &'a str) -> BrowserFuture<'a, String> {
            unreachable!("not used by ensure_browser_webview")
        }
        fn screenshot<'a>(
            &'a self,
            _tab_id: &'a str,
            _screenshots_dir: &'a Path,
        ) -> BrowserFuture<'a, PathBuf> {
            unreachable!("not used by ensure_browser_webview")
        }
        fn click<'a>(&'a self, _tab_id: &'a str, _x: f64, _y: f64) -> BrowserFuture<'a, ()> {
            unreachable!("not used by ensure_browser_webview")
        }
        fn list_tabs(&self) -> AppResult<Vec<BrowserTabInfo>> {
            unreachable!("not used by ensure_browser_webview")
        }
        fn snapshot<'a>(&'a self, _tab_id: &'a str) -> BrowserFuture<'a, BrowserDomSnapshot> {
            unreachable!("not used by ensure_browser_webview")
        }
        fn click_element<'a>(
            &'a self,
            _tab_id: &'a str,
            _page_token: &'a str,
            _element_id: u32,
        ) -> BrowserFuture<'a, ()> {
            unreachable!("not used by ensure_browser_webview")
        }
        fn fill<'a>(
            &'a self,
            _tab_id: &'a str,
            _page_token: &'a str,
            _element_id: u32,
            _text: &'a str,
        ) -> BrowserFuture<'a, ()> {
            unreachable!("not used by ensure_browser_webview")
        }
        fn press_key<'a>(
            &'a self,
            _tab_id: &'a str,
            _page_token: &'a str,
            _key: &'a str,
        ) -> BrowserFuture<'a, ()> {
            unreachable!("not used by ensure_browser_webview")
        }
        fn scroll<'a>(
            &'a self,
            _tab_id: &'a str,
            _page_token: &'a str,
            _delta_x: f64,
            _delta_y: f64,
        ) -> BrowserFuture<'a, ()> {
            unreachable!("not used by ensure_browser_webview")
        }
        fn close(&self, _tab_id: &str) -> AppResult<()> {
            unreachable!("not used by ensure_browser_webview")
        }
    }

    async fn ensure(
        fake: &Arc<FakeBrowser>,
        tab_id: &str,
    ) -> (Result<BrowserWebviewAttach, String>, std::time::Duration) {
        let browser: Arc<dyn BrowserControl> = fake.clone();
        let started = tokio::time::Instant::now();
        let result = ensure_browser_webview(&browser, tab_id, URL).await;
        (result, started.elapsed())
    }

    #[tokio::test(start_paused = true)]
    async fn frontend_webview_ready_immediately_skips_backend() {
        let fake = FakeBrowser::new(Some(1), Ok(true));
        let (result, elapsed) = ensure(&fake, "tab-1").await;

        assert_eq!(result, Ok(BrowserWebviewAttach::Frontend));
        assert_eq!(elapsed, std::time::Duration::ZERO);
        assert_eq!(fake.contains_calls(), ["tab-1"]);
        assert!(fake.ensure_calls().is_empty(), "前端已建好就不能再补建");
    }

    #[tokio::test(start_paused = true)]
    async fn frontend_webview_ready_within_grace_skips_backend() {
        let fake = FakeBrowser::new(Some(5), Ok(true));
        let (result, elapsed) = ensure(&fake, "tab-1").await;

        assert_eq!(result, Ok(BrowserWebviewAttach::Frontend));
        assert_eq!(fake.contains_calls().len(), 5);
        assert!(
            elapsed < std::time::Duration::from_millis(1500),
            "{elapsed:?}"
        );
        assert!(fake.ensure_calls().is_empty());
    }

    /// 前端宽限期（1.5s）内一直没建：由后端按同一 tabId + URL 隐藏补建，
    /// 返回 Background 时 webview 必须真的存在。
    #[tokio::test(start_paused = true)]
    async fn frontend_timeout_falls_back_to_backend_webview() {
        let fake = FakeBrowser::new(None, Ok(true));
        let (result, elapsed) = ensure(&fake, "tab-hidden").await;

        assert_eq!(result, Ok(BrowserWebviewAttach::Background));
        assert!(
            elapsed >= std::time::Duration::from_millis(1500),
            "必须先给前端完整的宽限期: {elapsed:?}"
        );
        assert!(fake.contains_calls().len() > 1, "宽限期内要轮询");
        assert_eq!(
            fake.ensure_calls(),
            [("tab-hidden".to_string(), URL.to_string())]
        );
        assert!(
            fake.contains("tab-hidden"),
            "Ok 必须代表 webview 已就绪，不只是有标签记录"
        );
    }

    /// 补建时发现已存在（前端恰好在宽限期结束后建好）：按 Frontend 报告。
    #[tokio::test(start_paused = true)]
    async fn backend_ensure_finding_existing_webview_reports_frontend() {
        let fake = FakeBrowser::new(None, Ok(false));
        let (result, _) = ensure(&fake, "tab-1").await;

        assert_eq!(result, Ok(BrowserWebviewAttach::Frontend));
        assert_eq!(fake.ensure_calls().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn backend_ensure_failure_propagates() {
        let fake = FakeBrowser::new(None, Err(AppError::from("webview boom")));
        let (result, _) = ensure(&fake, "tab-1").await;

        let error = result.expect_err("补建失败不能报成功");
        assert!(error.contains("webview boom"), "{error}");
        assert!(!fake.contains("tab-1"));
    }

    #[test]
    fn browser_tab_id_is_read_from_frontend_reply() {
        assert_eq!(
            browser_tab_id_from_response(r#"{"tabId":"tab-7","requestId":"req-1"}"#).as_deref(),
            Some("tab-7")
        );
        for invalid in [
            r#"{"tabId":"   "}"#,
            r#"{"tabId":""}"#,
            r#"{"tabId":7}"#,
            r#"{"requestId":"req-1"}"#,
            "not json",
        ] {
            assert_eq!(browser_tab_id_from_response(invalid), None, "{invalid}");
        }
    }

    /// 前端应答里的实际 tabId（不是 requestId、不是事件里的预分配 id）原样交给端口。
    #[tokio::test(start_paused = true)]
    async fn actual_tab_id_from_reply_is_what_reaches_the_port() {
        let fake = FakeBrowser::new(None, Ok(true));
        let tab_id = browser_tab_id_from_response(r#"{"tabId":"tab-actual","requestId":"req-1"}"#)
            .expect("tab id");
        let (result, _) = ensure(&fake, &tab_id).await;

        assert_eq!(result, Ok(BrowserWebviewAttach::Background));
        assert!(fake.contains_calls().iter().all(|id| id == "tab-actual"));
        assert_eq!(
            fake.ensure_calls(),
            [("tab-actual".to_string(), URL.to_string())]
        );
    }
}
