//! 阶段 2.5：`BrowserControl` 端口。
//!
//! `browser_tools.rs` 的 MCP 工具原先每次都 `app_handle.state::<Arc<BrowserTabManager>>()`
//! 取管理器，再把 `&AppHandle` 传给它的每个方法。端口把「取管理器 + 带句柄调用」收成一处，
//! 方法与 `BrowserTabManager` 一一对应、错误类型不变（`AppResult`），工具层的结果文本因此不变。
//! 管理器在每次调用时才解析（与原来一样惰性），不在 `start()` 时一次性取值。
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
