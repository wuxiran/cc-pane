//! 内置浏览器端口（`BrowserControl`）的 DTO：标签列表与 DOM 快照（docs/123 S6）。
//!
//! 从 src-tauri `browser_service/computer_use.rs` 原样搬来，serde 形状不变；src-tauri 经
//! `crate::services::{BrowserDomSnapshot, ..}` 重导出，调用点不变。
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserViewport {
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserElement {
    pub id: u32,
    pub tag: String,
    pub role: String,
    pub name: String,
    pub text: String,
    pub disabled: bool,
    pub editable: bool,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserDomSnapshot {
    pub page_token: String,
    pub document_id: String,
    pub url: String,
    pub title: String,
    pub text: String,
    pub elements: Vec<BrowserElement>,
    pub truncated: bool,
    pub viewport: BrowserViewport,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserTabInfo {
    pub tab_id: String,
    pub url: String,
    pub title: String,
    pub visible: bool,
}
