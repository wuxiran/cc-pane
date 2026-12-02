//! 界面插件（docs/101 方案 A）：列表、安装、卸载、开关，外加 `ccplugin://` 协议。
use super::blocking;
use crate::utils::{AppError, AppResult};
use cc_panes_core::services::plugin_service::{PluginInfo, PluginManifest};
use cc_panes_core::services::PluginService;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::http::{header, Response, StatusCode};
use tauri::{AppHandle, Manager, State};

type Svc<'a> = State<'a, Arc<PluginService>>;

#[tauri::command]
pub async fn plugin_list(service: Svc<'_>) -> AppResult<Vec<PluginInfo>> {
    let service = service.inner().clone();
    blocking::run(move || Ok(service.list())).await
}

/// 安装确认框用：只读清单，不复制。
#[tauri::command]
pub async fn plugin_inspect(service: Svc<'_>, path: String) -> AppResult<PluginManifest> {
    let service = service.inner().clone();
    blocking::run(move || service.inspect(&PathBuf::from(path))).await
}

#[tauri::command]
pub async fn plugin_install(service: Svc<'_>, path: String) -> AppResult<PluginManifest> {
    let service = service.inner().clone();
    blocking::run(move || service.install_from_dir(&PathBuf::from(path))).await
}

#[tauri::command]
pub async fn plugin_install_example(service: Svc<'_>, id: String) -> AppResult<PluginManifest> {
    let service = service.inner().clone();
    blocking::run(move || service.install_example(&id)).await
}

#[tauri::command]
pub async fn plugin_uninstall(service: Svc<'_>, id: String) -> AppResult<()> {
    let service = service.inner().clone();
    blocking::run(move || service.uninstall(&id)).await
}

#[tauri::command]
pub async fn plugin_set_enabled(service: Svc<'_>, id: String, enabled: bool) -> AppResult<()> {
    let service = service.inner().clone();
    blocking::run(move || service.set_enabled(&id, enabled)).await
}

/// `ccplugin://localhost/<id>/<path>`（Windows 上是 `http://ccplugin.localhost/...`）。
/// 只读插件目录里的普通文件；带 CORS 头，主窗口才能把它当 ES 模块 import。
pub fn plugin_protocol(app: &AppHandle, uri_path: &str) -> Response<Vec<u8>> {
    let response = match serve(app, uri_path) {
        Ok((bytes, mime)) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(header::CACHE_CONTROL, "no-store")
            .body(bytes),
        Err(err) => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .body(err.to_string().into_bytes()),
    };
    response.unwrap_or_else(|_| Response::new(Vec::new()))
}

fn serve(app: &AppHandle, uri_path: &str) -> AppResult<(Vec<u8>, &'static str)> {
    let service = app
        .try_state::<Arc<PluginService>>()
        .ok_or_else(|| AppError::from("PluginService is not registered"))?;
    let decoded = urlencoding::decode(uri_path.trim_start_matches('/'))
        .map_err(|_| AppError::from("bad path"))?;
    let (id, relative) = decoded
        .split_once('/')
        .ok_or_else(|| AppError::from("bad path"))?;
    let file = service.resolve_file(id, relative)?;
    let bytes = std::fs::read(&file)?;
    Ok((bytes, mime_of(&file)))
}

fn mime_of(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("woff2") => "font/woff2",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("txt" | "md") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
