//! 界面插件（docs/101 方案 A）：列表、安装、卸载、开关，外加 `ccplugin://` 协议。
use super::blocking;
use crate::utils::{AppError, AppResult};
use cc_panes_core::services::plugin_service::{PluginInfo, PluginManifest, PluginMediaFile};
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

/// `purge_data` 为 true 时连 `plugin-data/<id>` 一起删；默认保留数据。
#[tauri::command]
pub async fn plugin_uninstall(
    service: Svc<'_>,
    id: String,
    purge_data: Option<bool>,
) -> AppResult<()> {
    let service = service.inner().clone();
    blocking::run(move || service.uninstall(&id, purge_data.unwrap_or(false))).await
}

// ---- apiVersion 2：插件数据 / 媒体。每个命令先按磁盘上的清单核对权限 ----

#[tauri::command]
pub async fn plugin_data_get(
    service: Svc<'_>,
    plugin_id: String,
    key: String,
) -> AppResult<Option<serde_json::Value>> {
    let service = service.inner().clone();
    blocking::run(move || {
        service.require_permission(&plugin_id, "data")?;
        service.data_get(&plugin_id, &key)
    })
    .await
}

#[tauri::command]
pub async fn plugin_data_set(
    service: Svc<'_>,
    plugin_id: String,
    key: String,
    value: serde_json::Value,
) -> AppResult<()> {
    let service = service.inner().clone();
    blocking::run(move || {
        service.require_permission(&plugin_id, "data")?;
        service.data_set(&plugin_id, &key, &value)
    })
    .await
}

#[tauri::command]
pub async fn plugin_data_delete(
    service: Svc<'_>,
    plugin_id: String,
    key: String,
) -> AppResult<bool> {
    let service = service.inner().clone();
    blocking::run(move || {
        service.require_permission(&plugin_id, "data")?;
        service.data_delete(&plugin_id, &key)
    })
    .await
}

#[tauri::command]
pub async fn plugin_data_list(
    service: Svc<'_>,
    plugin_id: String,
    prefix: Option<String>,
) -> AppResult<Vec<String>> {
    let service = service.inner().clone();
    blocking::run(move || {
        service.require_permission(&plugin_id, "data")?;
        service.data_list(&plugin_id, prefix.as_deref())
    })
    .await
}

/// 媒体目录的绝对路径（前端据此拼 asset URL）。
#[tauri::command]
pub async fn plugin_media_dir(service: Svc<'_>, plugin_id: String) -> AppResult<String> {
    let service = service.inner().clone();
    blocking::run(move || {
        service.require_permission(&plugin_id, "files")?;
        Ok(service.media_dir(&plugin_id)?.to_string_lossy().to_string())
    })
    .await
}

#[tauri::command]
pub async fn plugin_media_import(
    service: Svc<'_>,
    plugin_id: String,
    path: String,
) -> AppResult<PluginMediaFile> {
    let service = service.inner().clone();
    blocking::run(move || {
        service.require_permission(&plugin_id, "files")?;
        service.media_import(&plugin_id, &PathBuf::from(path))
    })
    .await
}

#[tauri::command]
pub async fn plugin_media_remove(
    service: Svc<'_>,
    plugin_id: String,
    name: String,
) -> AppResult<bool> {
    let service = service.inner().clone();
    blocking::run(move || {
        service.require_permission(&plugin_id, "files")?;
        service.media_remove(&plugin_id, &name)
    })
    .await
}

#[tauri::command]
pub async fn plugin_media_list(service: Svc<'_>, plugin_id: String) -> AppResult<Vec<String>> {
    let service = service.inner().clone();
    blocking::run(move || {
        service.require_permission(&plugin_id, "files")?;
        service.media_list(&plugin_id)
    })
    .await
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
