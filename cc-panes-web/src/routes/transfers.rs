//! 手机 ⇄ 电脑文件传输（docs/119）：`/api/transfers*`。
//!
//! - 记录存取在 cc-panes-core `TransferService`（一条记录一个文件，桌面 app 与本进程共用）；
//! - 下载流式读盘、支持单段 `Range`（206 / 416），不整文件进内存；
//! - 上传 `PUT /api/transfers/upload` 原始请求体流式写盘（先写 `.partial-*` 再改名），4 GiB 上限；
//! - toPhone 新建后由本进程的后台任务推送（桌面 app 建的记录也一样，见 `spawn_background`）。
//!
//! 设备令牌调用方只看得到发给自己（或全部设备）的 toPhone；Cookie 会话 / 本机看全部。

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::{
    body::Body,
    extract::{Extension, Path as AxumPath, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use cc_panes_core::models::transfer::{
    TransferDirection, TransferRecord, TransferSender, TransferView, TRANSFER_TTL_MS,
};
use cc_panes_core::services::transfer_service::{guess_mime, new_transfer_id, now_ms};
use cc_panes_core::services::{
    CreateToPhone, DeviceTokenRecord, DeviceTokenService, TransferError, TransferService,
};
use futures_util::{Stream, StreamExt};
use serde::Deserialize;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use crate::state::AppState;
use crate::web_auth::DeviceTokenAuth;

/// 单个上传文件上限：4 GiB。
pub const MAX_UPLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// 推送扫描间隔。
const PUSH_POLL_INTERVAL: Duration = Duration::from_secs(3);
/// 只补推这么新的记录：web 进程晚启动时不把几天前的传输再推一遍。
const PUSH_MAX_AGE_MS: i64 = 10 * 60 * 1000;
/// 过期清理间隔。
const CLEANUP_INTERVAL: Duration = Duration::from_secs(60 * 60);

static SERVICE: OnceLock<Arc<TransferService>> = OnceLock::new();

/// 启动时调用：建服务、清一次过期记录。
pub fn init(data_dir: &Path) -> Arc<TransferService> {
    let service = SERVICE
        .get_or_init(|| Arc::new(TransferService::in_data_dir(data_dir)))
        .clone();
    let removed = service.cleanup_expired(now_ms());
    if removed > 0 {
        tracing::info!(removed, "transfers: dropped expired records");
    }
    service
}

/// 处理函数内部的错误（小体积，返回前再转成 Response）。
type Rejection = (StatusCode, String);

fn reject(status: StatusCode, message: &str) -> Rejection {
    (status, message.to_string())
}

fn service() -> Result<Arc<TransferService>, Rejection> {
    SERVICE.get().cloned().ok_or_else(|| {
        reject(
            StatusCode::SERVICE_UNAVAILABLE,
            "Transfers are not configured",
        )
    })
}

/// 后台任务：推送新的 toPhone（含桌面 app 建的），并定时清理过期记录。须在 tokio 运行时内调用。
pub fn spawn_background(service: Arc<TransferService>, device_tokens: Arc<DeviceTokenService>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(PUSH_POLL_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_cleanup = std::time::Instant::now();
        loop {
            interval.tick().await;
            let svc = service.clone();
            let pending =
                tokio::task::spawn_blocking(move || pending_pushes(&svc.list(), now_ms()))
                    .await
                    .unwrap_or_default();
            for record in pending {
                if crate::push::push_transfer(&device_tokens, &record)
                    .await
                    .is_some()
                {
                    let _ = service.mark_pushed(&record.id, now_ms());
                }
            }
            if last_cleanup.elapsed() >= CLEANUP_INTERVAL {
                last_cleanup = std::time::Instant::now();
                let svc = service.clone();
                let _ = tokio::task::spawn_blocking(move || svc.cleanup_expired(now_ms())).await;
            }
        }
    });
}

/// 该推而未推的：toPhone、没推过、没过期、足够新。
pub fn pending_pushes(records: &[TransferRecord], now: i64) -> Vec<TransferRecord> {
    records
        .iter()
        .filter(|r| r.direction == TransferDirection::ToPhone)
        .filter(|r| r.pushed_at.is_none())
        .filter(|r| !r.is_expired_at(now))
        .filter(|r| now - r.created_at <= PUSH_MAX_AGE_MS)
        .cloned()
        .collect()
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, message.to_string()).into_response()
}

/// 设备令牌调用方 → 它的令牌记录；Cookie 会话 / 本机 → None。带了令牌却验不过 → 401。
fn caller_device(
    state: &AppState,
    device: Option<&DeviceTokenAuth>,
) -> Result<Option<DeviceTokenRecord>, Rejection> {
    let Some(DeviceTokenAuth(token)) = device else {
        return Ok(None);
    };
    state
        .web_auth
        .device_tokens()
        .and_then(|tokens| tokens.verify(token))
        .map(Some)
        .ok_or_else(|| reject(StatusCode::UNAUTHORIZED, "Device token is not valid"))
}

#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    pub since: Option<i64>,
}

/// 列表（纯函数，便于单测）：按调用方设备过滤、算 delivered、按 since 截断。
pub fn list_views(
    records: Vec<TransferRecord>,
    device_id: Option<&str>,
    since: Option<i64>,
    now: i64,
) -> Vec<TransferView> {
    records
        .into_iter()
        .filter(|r| match device_id {
            Some(device) => r.visible_to_device(device, now),
            None => true,
        })
        .filter(|r| since.is_none_or(|since| r.created_at > since))
        .map(|r| r.view(device_id))
        .collect()
}

pub async fn list(
    State(state): State<AppState>,
    device: Option<Extension<DeviceTokenAuth>>,
    Query(query): Query<ListQuery>,
) -> Response {
    let service = match service() {
        Ok(service) => service,
        Err(rejection) => return rejection.into_response(),
    };
    let caller = match caller_device(&state, device.as_deref()) {
        Ok(caller) => caller,
        Err(rejection) => return rejection.into_response(),
    };
    let records = tokio::task::spawn_blocking(move || service.list())
        .await
        .unwrap_or_default();
    let views = list_views(
        records,
        caller.as_ref().map(|r| r.id.as_str()),
        query.since,
        now_ms(),
    );
    Json(serde_json::json!({ "transfers": views })).into_response()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateRequest {
    pub path: String,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub sender: Option<String>,
    #[serde(default)]
    pub sender_label: Option<String>,
}

pub fn transfer_error_response(err: TransferError) -> Response {
    let status = match &err {
        TransferError::NotFound(_) => StatusCode::NOT_FOUND,
        TransferError::NotAFile(_) | TransferError::Invalid(_) => StatusCode::BAD_REQUEST,
        TransferError::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    error(status, &err.to_string())
}

pub async fn create(
    State(state): State<AppState>,
    device: Option<Extension<DeviceTokenAuth>>,
    Json(request): Json<CreateRequest>,
) -> Response {
    let service = match service() {
        Ok(service) => service,
        Err(rejection) => return rejection.into_response(),
    };
    if let Err(rejection) = caller_device(&state, device.as_deref()) {
        return rejection.into_response();
    }
    let result = tokio::task::spawn_blocking(move || {
        service.create_to_phone(CreateToPhone {
            path: request.path,
            device_id: request.device_id,
            note: request.note,
            sender: request.sender,
            sender_label: request.sender_label,
        })
    })
    .await;
    match result {
        Ok(Ok(record)) => Json(record.view(None)).into_response(),
        Ok(Err(err)) => transfer_error_response(err),
        Err(join) => error(StatusCode::INTERNAL_SERVER_ERROR, &join.to_string()),
    }
}

/// 设备能不能动这条：能看见的 toPhone，或自己传上来的 toComputer。
fn device_may_access(record: &TransferRecord, device_id: &str, now: i64) -> bool {
    record.visible_to_device(device_id, now)
        || (record.direction == TransferDirection::ToComputer
            && record.source_device_id.as_deref() == Some(device_id))
}

/// 取记录并做设备可见性检查；看不见的一律 404（不泄露存在性）。
async fn load_for_caller(
    state: &AppState,
    device: Option<&DeviceTokenAuth>,
    id: String,
) -> Result<
    (
        Arc<TransferService>,
        TransferRecord,
        Option<DeviceTokenRecord>,
    ),
    Rejection,
> {
    let service = service()?;
    let caller = caller_device(state, device)?;
    let svc = service.clone();
    let record = tokio::task::spawn_blocking(move || svc.get(&id))
        .await
        .ok()
        .flatten()
        .ok_or_else(|| reject(StatusCode::NOT_FOUND, "Transfer not found"))?;
    if let Some(device) = &caller {
        if !device_may_access(&record, &device.id, now_ms()) {
            return Err(reject(StatusCode::NOT_FOUND, "Transfer not found"));
        }
    }
    Ok((service, record, caller))
}

pub async fn ack(
    State(state): State<AppState>,
    device: Option<Extension<DeviceTokenAuth>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let (service, record, caller) = match load_for_caller(&state, device.as_deref(), id).await {
        Ok(found) => found,
        Err(rejection) => return rejection.into_response(),
    };
    // 本机 / 网页会话没有设备身份：ack 无意义，原样返回。
    let Some(caller) = caller else {
        return Json(record.view(None)).into_response();
    };
    let device_id = caller.id.clone();
    let id = record.id.clone();
    match tokio::task::spawn_blocking(move || service.ack(&id, &device_id)).await {
        Ok(Ok(Some(updated))) => Json(updated.view(Some(&caller.id))).into_response(),
        Ok(Ok(None)) => error(StatusCode::NOT_FOUND, "Transfer not found"),
        Ok(Err(err)) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{err:#}")),
        Err(join) => error(StatusCode::INTERNAL_SERVER_ERROR, &join.to_string()),
    }
}

pub async fn remove(
    State(state): State<AppState>,
    device: Option<Extension<DeviceTokenAuth>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let (service, record, _) = match load_for_caller(&state, device.as_deref(), id).await {
        Ok(found) => found,
        Err(rejection) => return rejection.into_response(),
    };
    match tokio::task::spawn_blocking(move || service.delete(&record.id)).await {
        Ok(Ok(_)) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(err)) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{err:#}")),
        Err(join) => error(StatusCode::INTERNAL_SERVER_ERROR, &join.to_string()),
    }
}

// ---------------------------------------------------------------------------
// 下载
// ---------------------------------------------------------------------------

/// `Range` 头的解析结果（只支持单段；多段 / 语法不认识按 RFC 9110 忽略，回整文件）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeOutcome {
    Full,
    /// 闭区间 [start, end]。
    Partial {
        start: u64,
        end: u64,
    },
    Unsatisfiable,
}

pub fn parse_range(header: Option<&str>, size: u64) -> RangeOutcome {
    let Some(raw) = header.map(str::trim) else {
        return RangeOutcome::Full;
    };
    let Some(spec) = raw.strip_prefix("bytes=") else {
        return RangeOutcome::Full;
    };
    let spec = spec.trim();
    if spec.contains(',') {
        return RangeOutcome::Full;
    }
    let Some((start_raw, end_raw)) = spec.split_once('-') else {
        return RangeOutcome::Full;
    };
    let (start_raw, end_raw) = (start_raw.trim(), end_raw.trim());
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if start_raw.is_empty() {
        // 后缀：最后 N 字节
        if !digits(end_raw) {
            return RangeOutcome::Full;
        }
        let Ok(suffix) = end_raw.parse::<u64>() else {
            return RangeOutcome::Full;
        };
        if suffix == 0 || size == 0 {
            return RangeOutcome::Unsatisfiable;
        }
        return RangeOutcome::Partial {
            start: size.saturating_sub(suffix),
            end: size - 1,
        };
    }
    if !digits(start_raw) || !(end_raw.is_empty() || digits(end_raw)) {
        return RangeOutcome::Full;
    }
    let Ok(start) = start_raw.parse::<u64>() else {
        return RangeOutcome::Full;
    };
    let end = if end_raw.is_empty() {
        None
    } else {
        match end_raw.parse::<u64>() {
            Ok(end) => Some(end),
            Err(_) => return RangeOutcome::Full,
        }
    };
    if end.is_some_and(|end| end < start) {
        return RangeOutcome::Full;
    }
    if start >= size {
        return RangeOutcome::Unsatisfiable;
    }
    let last = size - 1;
    RangeOutcome::Partial {
        start,
        end: end.map_or(last, |end| end.min(last)),
    }
}

/// `Content-Disposition: attachment; filename="<ASCII 兜底>"; filename*=UTF-8''<百分号编码>`。
pub fn content_disposition(file_name: &str) -> String {
    let fallback: String = file_name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut encoded = String::new();
    for byte in file_name.bytes() {
        if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

/// 把磁盘文件按 Range 流式回给客户端。文件没了 → 410。
pub async fn serve_file(
    path: &Path,
    file_name: &str,
    mime_type: &str,
    range_header: Option<&str>,
) -> Response {
    let mut file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(err) => {
            // Windows 打开目录报 PermissionDenied（不是 NotFound）：路径已不是普通文件同样算 410
            let not_a_file = tokio::fs::metadata(path)
                .await
                .map(|metadata| !metadata.is_file())
                .unwrap_or(false);
            if err.kind() == std::io::ErrorKind::NotFound || not_a_file {
                return error(
                    StatusCode::GONE,
                    "The file no longer exists on this computer",
                );
            }
            return error(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string());
        }
    };
    let size = match file.metadata().await {
        Ok(metadata) if metadata.is_file() => metadata.len(),
        Ok(_) => {
            return error(
                StatusCode::GONE,
                "The file no longer exists on this computer",
            )
        }
        Err(err) => return error(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    };
    let mut headers = HeaderMap::new();
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(mime_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    if let Ok(value) = HeaderValue::from_str(&content_disposition(file_name)) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    match parse_range(range_header, size) {
        RangeOutcome::Unsatisfiable => {
            if let Ok(value) = HeaderValue::from_str(&format!("bytes */{size}")) {
                headers.insert(header::CONTENT_RANGE, value);
            }
            (StatusCode::RANGE_NOT_SATISFIABLE, headers).into_response()
        }
        RangeOutcome::Full => {
            headers.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
            let stream = tokio_util::io::ReaderStream::new(file);
            (StatusCode::OK, headers, Body::from_stream(stream)).into_response()
        }
        RangeOutcome::Partial { start, end } => {
            if let Err(err) = file.seek(std::io::SeekFrom::Start(start)).await {
                return error(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string());
            }
            let length = end - start + 1;
            headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
            if let Ok(value) = HeaderValue::from_str(&format!("bytes {start}-{end}/{size}")) {
                headers.insert(header::CONTENT_RANGE, value);
            }
            let stream =
                tokio_util::io::ReaderStream::new(tokio::io::AsyncReadExt::take(file, length));
            (
                StatusCode::PARTIAL_CONTENT,
                headers,
                Body::from_stream(stream),
            )
                .into_response()
        }
    }
}

pub async fn content(
    State(state): State<AppState>,
    device: Option<Extension<DeviceTokenAuth>>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    let (_, record, _) = match load_for_caller(&state, device.as_deref(), id).await {
        Ok(found) => found,
        Err(rejection) => return rejection.into_response(),
    };
    let range = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok());
    serve_file(
        Path::new(&record.path),
        &record.file_name,
        &record.mime_type,
        range,
    )
    .await
}

// ---------------------------------------------------------------------------
// 上传
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadQuery {
    pub file_name: Option<String>,
    pub session_id: Option<String>,
}

/// 流式写盘：先写 `.partial-<uuid>`，完整后改名为最终文件名；超限 / 出错删掉半截文件。
/// 返回（最终路径，字节数，清洗后的文件名）。
pub async fn save_upload_stream<S, E>(
    dir: &Path,
    raw_name: &str,
    mut stream: S,
    limit: u64,
) -> Result<(PathBuf, u64, String), (StatusCode, String)>
where
    S: Stream<Item = Result<axum::body::Bytes, E>> + Unpin,
    E: std::fmt::Display,
{
    let internal = |e: std::io::Error| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    tokio::fs::create_dir_all(dir).await.map_err(internal)?;
    let clean = super::attachments::safe_file_name(raw_name);
    let partial = dir.join(format!(".partial-{}", new_transfer_id()));
    let mut file = tokio::fs::File::create(&partial).await.map_err(internal)?;
    let mut written: u64 = 0;
    let outcome: Result<(), (StatusCode, String)> = async {
        while let Some(chunk) = stream.next().await {
            let chunk =
                chunk.map_err(|e| (StatusCode::BAD_REQUEST, format!("Upload interrupted: {e}")))?;
            written += chunk.len() as u64;
            if written > limit {
                return Err((
                    StatusCode::PAYLOAD_TOO_LARGE,
                    format!("File exceeds {} bytes", limit),
                ));
            }
            file.write_all(&chunk).await.map_err(internal)?;
        }
        file.flush().await.map_err(internal)?;
        file.sync_all().await.map_err(internal)?;
        Ok(())
    }
    .await;
    drop(file);
    if let Err(err) = outcome {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(err);
    }
    let final_name = format!(
        "{}_{}_{}",
        chrono::Local::now().format("%Y%m%d_%H%M%S"),
        &super::attachments::random_suffix()[..6],
        clean
    );
    let final_path = dir.join(final_name);
    if let Err(err) = tokio::fs::rename(&partial, &final_path).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(internal(err));
    }
    Ok((final_path, written, clean))
}

/// 上传完成后的记录（纯函数）。
pub fn upload_record(
    path: &Path,
    size: u64,
    clean_name: &str,
    device: Option<&DeviceTokenRecord>,
    session_id: Option<String>,
    now: i64,
) -> TransferRecord {
    TransferRecord {
        id: new_transfer_id(),
        direction: TransferDirection::ToComputer,
        file_name: clean_name.to_string(),
        size,
        mime_type: guess_mime(clean_name),
        path: path.to_string_lossy().to_string(),
        note: None,
        sender: TransferSender::Device,
        sender_label: Some(
            device
                .map(|d| d.name.trim().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "Web".to_string()),
        ),
        target_device_id: None,
        source_device_id: device.map(|d| d.id.clone()),
        session_id: session_id
            .map(|s| s.trim().chars().take(200).collect::<String>())
            .filter(|s| !s.is_empty()),
        created_at: now,
        expires_at: now + TRANSFER_TTL_MS,
        source_mtime: Some(now),
        delivered_to: Vec::new(),
        pushed_at: None,
    }
}

pub async fn upload(
    State(state): State<AppState>,
    device: Option<Extension<DeviceTokenAuth>>,
    Query(query): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let service = match service() {
        Ok(service) => service,
        Err(rejection) => return rejection.into_response(),
    };
    let caller = match caller_device(&state, device.as_deref()) {
        Ok(caller) => caller,
        Err(rejection) => return rejection.into_response(),
    };
    let Some(dir) = super::attachments::uploads_dir() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Upload directory is not configured",
        );
    };
    // 声明了超限的长度就别收了
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|len| len > MAX_UPLOAD_BYTES) {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "File exceeds 4 GiB");
    }
    let raw_name = query.file_name.unwrap_or_default();
    let stream = body.into_data_stream();
    let (path, size, clean) =
        match save_upload_stream(&dir, &raw_name, stream, MAX_UPLOAD_BYTES).await {
            Ok(saved) => saved,
            Err((status, message)) => return error(status, &message),
        };
    let record = upload_record(
        &path,
        size,
        &clean,
        caller.as_ref(),
        query.session_id,
        now_ms(),
    );
    let svc = service.clone();
    let to_insert = record.clone();
    match tokio::task::spawn_blocking(move || svc.insert(&to_insert)).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => return error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{err:#}")),
        Err(join) => return error(StatusCode::INTERNAL_SERVER_ERROR, &join.to_string()),
    }
    tracing::info!(transfer = %record.id, size, "transfers: received upload");
    let caller_id = caller.as_ref().map(|c| c.id.clone());
    Json(record.view(caller_id.as_deref())).into_response()
}

#[cfg(test)]
#[path = "transfers_tests.rs"]
mod tests;
