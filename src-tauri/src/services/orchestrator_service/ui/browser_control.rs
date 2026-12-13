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

/// 2.5 特征测试：只钉**编排层契约**——宽限期多长、多久探测一次、过期后对同一 tabId + URL
/// 调一次 `ensure_background`、按它的结果报 Frontend / Background / 错误，以及工具层把前端
/// 应答里的实际 tabId 交给端口。原生 webview 是否真的就绪由 `BrowserTabManager` 负责，
/// 假实现证明不了，需要集成测试覆盖。
#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::AppError;
    use std::collections::HashMap;
    use std::time::Duration;

    const URL: &str = "http://localhost:3000/";

    /// 原生 view 是谁建的。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ViewOrigin {
        Frontend,
        Backend,
    }

    /// 假浏览器只维护「哪些 tab 有原生 view、谁建的」，不替编排层自证就绪：
    /// - 前端在第 `frontend_ready_at_probe` 次 `contains` 探测时建好 view（`None` = 宽限期内从不）；
    /// - `frontend_lands_before_ensure`：前端恰好在宽限期过后、后端补建之前建好——
    ///   这是 `ensure_background` 返回 `Ok(false)`（已存在）的唯一真实来源；
    /// - `ensure_background` 按 view 的真实状态作答：已有 → `Ok(false)`，没有 → 后端建一个并 `Ok(true)`。
    ///   假实现不会凭空返回 `Ok(false)`。
    struct FakeBrowser {
        frontend_ready_at_probe: Option<usize>,
        frontend_lands_before_ensure: bool,
        ensure_error: Mutex<Option<AppError>>,
        views: Mutex<HashMap<String, ViewOrigin>>,
        probes: Mutex<Vec<(String, tokio::time::Instant)>>,
        ensure_calls: Mutex<Vec<(String, String, tokio::time::Instant)>>,
    }

    impl FakeBrowser {
        fn new(frontend_ready_at_probe: Option<usize>) -> Arc<Self> {
            Arc::new(Self {
                frontend_ready_at_probe,
                frontend_lands_before_ensure: false,
                ensure_error: Mutex::new(None),
                views: Mutex::new(HashMap::new()),
                probes: Mutex::new(Vec::new()),
                ensure_calls: Mutex::new(Vec::new()),
            })
        }

        fn frontend_lands_before_ensure() -> Arc<Self> {
            let mut fake = Arc::into_inner(Self::new(None)).expect("sole owner");
            fake.frontend_lands_before_ensure = true;
            Arc::new(fake)
        }

        fn failing(error: &str) -> Arc<Self> {
            let fake = Self::new(None);
            *fake.ensure_error.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(AppError::from(error));
            fake
        }

        fn probe_ids(&self) -> Vec<String> {
            self.probes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|(id, _)| id.clone())
                .collect()
        }

        /// 每次探测相对 `started` 的偏移。
        fn probe_offsets(&self, started: tokio::time::Instant) -> Vec<Duration> {
            self.probes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|(_, at)| at.duration_since(started))
                .collect()
        }

        fn ensure_calls(&self) -> Vec<(String, String)> {
            self.ensure_calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|(id, url, _)| (id.clone(), url.clone()))
                .collect()
        }

        fn ensure_offsets(&self, started: tokio::time::Instant) -> Vec<Duration> {
            self.ensure_calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|(_, _, at)| at.duration_since(started))
                .collect()
        }

        fn view(&self, tab_id: &str) -> Option<ViewOrigin> {
            self.views
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(tab_id)
                .copied()
        }
    }

    impl BrowserControl for FakeBrowser {
        fn contains(&self, tab_id: &str) -> bool {
            let probe_count = {
                let mut probes = self.probes.lock().unwrap_or_else(|e| e.into_inner());
                probes.push((tab_id.to_string(), tokio::time::Instant::now()));
                probes.len()
            };
            let mut views = self.views.lock().unwrap_or_else(|e| e.into_inner());
            if self
                .frontend_ready_at_probe
                .is_some_and(|n| probe_count >= n)
            {
                views
                    .entry(tab_id.to_string())
                    .or_insert(ViewOrigin::Frontend);
            }
            views.contains_key(tab_id)
        }

        fn ensure_background(&self, tab_id: &str, url: &str) -> AppResult<bool> {
            self.ensure_calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((
                    tab_id.to_string(),
                    url.to_string(),
                    tokio::time::Instant::now(),
                ));
            let mut views = self.views.lock().unwrap_or_else(|e| e.into_inner());
            if self.frontend_lands_before_ensure {
                views
                    .entry(tab_id.to_string())
                    .or_insert(ViewOrigin::Frontend);
            }
            if let Some(error) = self
                .ensure_error
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                return Err(error);
            }
            if views.contains_key(tab_id) {
                return Ok(false);
            }
            views.insert(tab_id.to_string(), ViewOrigin::Backend);
            Ok(true)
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

    struct Run {
        result: Result<BrowserWebviewAttach, String>,
        started: tokio::time::Instant,
        elapsed: Duration,
    }

    async fn ensure(fake: &Arc<FakeBrowser>, tab_id: &str) -> Run {
        let browser: Arc<dyn BrowserControl> = fake.clone();
        let started = tokio::time::Instant::now();
        let result = ensure_browser_webview(&browser, tab_id, URL).await;
        Run {
            result,
            started,
            elapsed: started.elapsed(),
        }
    }

    /// 0ms、50ms、…、1450ms：宽限期内共 30 次探测。
    fn probe_schedule() -> Vec<Duration> {
        (0..30).map(|i| Duration::from_millis(50 * i)).collect()
    }

    #[test]
    fn grace_and_poll_constants_are_pinned() {
        assert_eq!(BROWSER_FRONTEND_GRACE, Duration::from_millis(1500));
        assert_eq!(BROWSER_FRONTEND_POLL, Duration::from_millis(50));
    }

    #[tokio::test(start_paused = true)]
    async fn frontend_view_present_at_first_probe_skips_backend() {
        let fake = FakeBrowser::new(Some(1));
        let run = ensure(&fake, "tab-1").await;

        assert_eq!(run.result, Ok(BrowserWebviewAttach::Frontend));
        assert_eq!(run.elapsed, Duration::ZERO);
        assert_eq!(fake.probe_ids(), ["tab-1"]);
        assert!(fake.ensure_calls().is_empty(), "前端已建好就不能再补建");
    }

    /// 宽限期最后一刻（1450ms，第 30 次探测）前端才建好：仍在等待窗口内，按 Frontend 报告，
    /// 不调后端补建。宽限期被缩短时这里会退化成补建。
    #[tokio::test(start_paused = true)]
    async fn frontend_view_at_last_probe_before_grace_skips_backend() {
        let fake = FakeBrowser::new(Some(30));
        let run = ensure(&fake, "tab-1").await;

        assert_eq!(run.result, Ok(BrowserWebviewAttach::Frontend));
        assert_eq!(fake.probe_offsets(run.started), probe_schedule());
        assert_eq!(run.elapsed, Duration::from_millis(1450));
        assert!(fake.ensure_calls().is_empty(), "宽限期内不能补建");
        assert_eq!(fake.view("tab-1"), Some(ViewOrigin::Frontend));
    }

    /// 前端始终没建：每 50ms 探测一次直到 1450ms，恰好在 1500ms（不早不晚）按同一 tabId + URL
    /// 调一次后端补建，`Ok(true)` 报 Background。
    #[tokio::test(start_paused = true)]
    async fn never_ready_frontend_triggers_backend_create_exactly_at_grace() {
        let fake = FakeBrowser::new(None);
        let run = ensure(&fake, "tab-hidden").await;

        assert_eq!(run.result, Ok(BrowserWebviewAttach::Background));
        assert_eq!(
            fake.probe_offsets(run.started),
            probe_schedule(),
            "宽限期内按 50ms 轮询，到 1500ms 停止"
        );
        assert_eq!(
            fake.ensure_offsets(run.started),
            [Duration::from_millis(1500)],
            "补建恰好发生在宽限期结束时"
        );
        assert_eq!(run.elapsed, Duration::from_millis(1500));
        assert_eq!(
            fake.ensure_calls(),
            [("tab-hidden".to_string(), URL.to_string())]
        );
        assert_eq!(fake.view("tab-hidden"), Some(ViewOrigin::Backend));
    }

    /// 宽限期刚过前端才建好，后端补建发现已存在（`Ok(false)`）：按 Frontend 报告。
    #[tokio::test(start_paused = true)]
    async fn view_created_externally_after_grace_reports_frontend() {
        let fake = FakeBrowser::frontend_lands_before_ensure();
        let run = ensure(&fake, "tab-1").await;

        assert_eq!(run.result, Ok(BrowserWebviewAttach::Frontend));
        assert_eq!(
            fake.ensure_calls(),
            [("tab-1".to_string(), URL.to_string())]
        );
        assert_eq!(
            fake.view("tab-1"),
            Some(ViewOrigin::Frontend),
            "Ok(false) 只对应外部（前端）已建好的 view，后端没有再建"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn backend_ensure_failure_propagates() {
        let fake = FakeBrowser::failing("webview boom");
        let run = ensure(&fake, "tab-1").await;

        let error = run.result.expect_err("补建失败不能报成功");
        assert!(error.contains("webview boom"), "{error}");
        assert_eq!(fake.view("tab-1"), None);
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

    fn open_event() -> BrowserOpenTabEvent {
        let mut event =
            BrowserOpenTabEvent::try_new_with(URL, Some("Dev"), None, true).expect("event");
        event.request_id = Some("req-1".to_string());
        assert_ne!(event.tab_id, "tab-actual");
        event
    }

    async fn finish(fake: &Arc<FakeBrowser>, event: &BrowserOpenTabEvent, reply: &str) -> String {
        let browser: Arc<dyn BrowserControl> = fake.clone();
        finish_open_browser_tab(&browser, event, reply).await
    }

    /// `open_browser_tab` 的收尾步骤：前端复用已有标签时应答里的 tabId 与事件预分配的不同，
    /// 端口收到的、工具返回的都必须是应答里的那个。
    #[tokio::test(start_paused = true)]
    async fn open_browser_tab_uses_reply_tab_id_not_preallocated_one() {
        let fake = FakeBrowser::new(None);
        let event = open_event();
        let output = finish(
            &fake,
            &event,
            r#"{"tabId":"tab-actual","requestId":"req-1"}"#,
        )
        .await;

        assert!(!fake.probe_ids().is_empty());
        assert!(
            fake.probe_ids().iter().all(|id| id == "tab-actual"),
            "{:?}",
            fake.probe_ids()
        );
        assert_eq!(
            fake.ensure_calls(),
            [("tab-actual".to_string(), event.url.clone())]
        );
        let value: serde_json::Value = serde_json::from_str(&output).expect(&output);
        assert_eq!(
            value,
            serde_json::json!({
                "success": true,
                "tabId": "tab-actual",
                "url": URL,
                "title": "Dev",
                "background": true,
                "note": "标签在用户当前没在看的布局里，页面已在后台加载，browser_* 工具可以直接用",
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn open_browser_tab_visible_frontend_view_has_no_background_note() {
        let fake = FakeBrowser::new(Some(1));
        let event = open_event();
        let output = finish(&fake, &event, r#"{"tabId":"tab-actual"}"#).await;

        assert_eq!(fake.probe_ids(), ["tab-actual"]);
        let value: serde_json::Value = serde_json::from_str(&output).expect(&output);
        assert_eq!(
            value,
            serde_json::json!({
                "success": true,
                "tabId": "tab-actual",
                "url": URL,
                "title": "Dev",
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn open_browser_tab_rejects_reply_without_tab_id_before_touching_port() {
        let fake = FakeBrowser::new(Some(1));
        let output = finish(&fake, &open_event(), r#"{"requestId":"req-1"}"#).await;

        assert_eq!(output, "错误: 前端未返回有效的浏览器 tabId");
        assert!(fake.probe_ids().is_empty());
        assert!(fake.ensure_calls().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn open_browser_tab_reports_backend_failure_with_reply_tab_id() {
        let fake = FakeBrowser::failing("webview boom");
        let output = finish(&fake, &open_event(), r#"{"tabId":"tab-actual"}"#).await;

        assert!(
            output.starts_with("错误: 标签 tab-actual 已打开"),
            "{output}"
        );
        assert!(output.contains("webview boom"), "{output}");
    }
}
