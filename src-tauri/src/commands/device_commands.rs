//! 设备（其他运行 CC-Panes 的服务器 / 电脑）：注册、部署、状态快照。
//! docs/111-multi-device.md
//!
//! 与对端的所有通信都走对端 cc-panes-web 的 HTTP API + 设备令牌：
//! - SSH 设备：`DeviceService` 建本地端口转发，访问 `http://127.0.0.1:<转发端口>`
//! - 直连设备：访问用户填写的地址（局域网 / Tailscale）

mod approvals;
mod remote_caller;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cc_panes_core::models::CreateSessionRequest;
use cc_panes_core::models::{DeviceAddRequest, DeviceConnection, DeviceEndpoint, DeviceSummary};
use cc_panes_core::services::device_client::{http, DeviceHttpError};
use cc_panes_core::services::device_deploy::{self, RemotePlatform};
use cc_panes_core::services::remote_terminal::RemoteSessionRouter;
use cc_panes_core::services::{
    DeviceDirectory, DeviceService, DeviceTokenService, TerminalBackend,
};
use cc_panes_core::utils::AppPaths;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::services::{OrchestratorService, SettingsService};
use crate::utils::{AppError, AppResult};

pub const DEVICE_DEPLOY_PROGRESS_EVENT: &str = "device-deploy-progress";
/// 开发期指定一个本地构建的服务端二进制（或发布包 .tar.gz），跳过下载。
const SERVER_BINARY_ENV: &str = "CCPANES_DEVICE_SERVER_BINARY";
const RELEASE_BASE: &str = "https://github.com/wuxiran/cc-pane/releases/download";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

async fn blocking<T, F>(task: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|error| AppError::from(error.to_string()))?
        .map_err(|error| AppError::from(format!("{error:#}")))
}

/// 设备面板的请求超时（短于组网默认值，面板会轮询）。
const PANEL_TIMEOUT: Duration = Duration::from_secs(12);
const DEPLOY_CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const PAIR_TIMEOUT: Duration = Duration::from_secs(15);

async fn get_json(
    endpoint: &DeviceEndpoint,
    path: &str,
    timeout: Duration,
) -> Result<serde_json::Value, DeviceHttpError> {
    http::request(endpoint, reqwest::Method::GET, path, None, timeout).await
}

#[tauri::command]
pub async fn device_list(service: State<'_, Arc<DeviceService>>) -> AppResult<Vec<DeviceSummary>> {
    let service = service.inner().clone();
    blocking(move || Ok(service.list())).await
}

#[tauri::command]
pub async fn device_add(
    request: DeviceAddRequest,
    service: State<'_, Arc<DeviceService>>,
) -> AppResult<DeviceSummary> {
    let service = service.inner().clone();
    blocking(move || {
        let device = service.add(request)?;
        service
            .summary(&device.id)
            .ok_or_else(|| anyhow::anyhow!("device vanished after add"))
    })
    .await
}

#[tauri::command]
pub async fn device_rename(
    id: String,
    name: String,
    service: State<'_, Arc<DeviceService>>,
) -> AppResult<()> {
    let service = service.inner().clone();
    blocking(move || service.rename(&id, &name).map(|_| ())).await
}

#[tauri::command]
pub async fn device_remove(
    id: String,
    service: State<'_, Arc<DeviceService>>,
    router: State<'_, Arc<RemoteSessionRouter>>,
) -> AppResult<()> {
    let service = service.inner().clone();
    router.forget_device(&id);
    blocking(move || service.remove(&id)).await
}

/// 在设备上新建会话（由对方按它自己的工作空间配置启动，MCP / 技能 / 记忆齐全）。
///
/// 只负责创建和登记路由；前端随后用 `adoptSession` 打开标签，经现有恢复路径
/// （`get_terminal_recovery_snapshot`）接上输出流，与重连本机会话走同一条路。
///
/// 开了 `orchestrator.allowRemoteCallers` 且是 direct 设备时，顺带给会话加一条回连本机
/// 编排的 MCP（访客令牌，见 `remote_caller`）；创建失败即吊销该令牌。
#[tauri::command]
pub async fn device_create_session(
    id: String,
    mut request: CreateSessionRequest,
    router: State<'_, Arc<RemoteSessionRouter>>,
    settings: State<'_, Arc<SettingsService>>,
    orchestrator: State<'_, Arc<OrchestratorService>>,
    app_paths: State<'_, Arc<AppPaths>>,
) -> AppResult<String> {
    let router = router.inner().clone();
    let orchestrator = orchestrator.inner().clone();
    let app_paths = app_paths.inner().clone();
    let allow_remote_callers = settings.get_settings().orchestrator.allow_remote_callers;
    let backend = router.device_backend(&id);
    tauri::async_runtime::spawn_blocking(move || {
        let ctx = remote_caller::RemoteCallerContext::resolve(
            &router,
            &orchestrator,
            app_paths.data_dir(),
            &id,
            allow_remote_callers,
        );
        let launch_id = remote_caller::attach(&ctx, &id, &mut request);
        let session_id = match backend.create_session(request) {
            Ok(session_id) => session_id,
            Err(error) => {
                if let Some(launch_id) = &launch_id {
                    remote_caller::revoke(&orchestrator, launch_id);
                }
                return Err(error);
            }
        };
        router.register(&session_id, &id);
        if let Some(launch_id) = &launch_id {
            router.register_launch(launch_id, &session_id);
        }
        Ok(session_id)
    })
    .await
    .map_err(|error| AppError::from(error.to_string()))?
}

/// 把设备上已在运行的会话登记到本机，随后由前端 `adoptSession` 打开。
#[tauri::command]
pub async fn device_attach_session(
    id: String,
    session_id: String,
    router: State<'_, Arc<RemoteSessionRouter>>,
) -> AppResult<()> {
    let router = router.inner().clone();
    tauri::async_runtime::spawn_blocking(move || router.attach_session(&session_id, &id))
        .await
        .map_err(|error| AppError::from(error.to_string()))?
}

#[tauri::command]
pub async fn device_pending_approvals(
    id: String,
    directory: State<'_, Arc<DeviceDirectory>>,
) -> AppResult<Vec<approvals::Pending>> {
    approvals::list(directory.inner().clone(), id).await
}

#[tauri::command]
pub async fn device_approve_stage(
    id: String,
    request: approvals::Decision,
    confirmed: bool,
    directory: State<'_, Arc<DeviceDirectory>>,
) -> AppResult<approvals::Receipt> {
    approvals::approve(directory.inner().clone(), id, request, confirmed).await
}

#[tauri::command]
pub async fn device_set_token(
    id: String,
    token: String,
    service: State<'_, Arc<DeviceService>>,
) -> AppResult<()> {
    let service = service.inner().clone();
    blocking(move || service.set_token(&id, &token)).await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSnapshot {
    pub device_id: String,
    pub online: bool,
    /// `ssh` 连不上 SSH；`unreachable` SSH 通但服务没起来（多半未部署）；
    /// `unauthorized` 令牌无效；`error` 其他
    pub error_kind: Option<&'static str>,
    pub error: Option<String>,
    pub info: Option<serde_json::Value>,
    pub environment: Option<serde_json::Value>,
    pub workspaces: Option<serde_json::Value>,
    pub sessions: Option<serde_json::Value>,
    /// 最近启动记录：前端用 ptySessionId 把会话对到项目 / CLI
    pub launches: Option<serde_json::Value>,
}

impl DeviceSnapshot {
    fn failed(device_id: String, kind: &'static str, error: String) -> Self {
        Self {
            device_id,
            online: false,
            error_kind: Some(kind),
            error: Some(error),
            info: None,
            environment: None,
            workspaces: None,
            sessions: None,
            launches: None,
        }
    }
}

fn http_error(error: DeviceHttpError) -> (&'static str, String) {
    match error {
        DeviceHttpError::Unauthorized => (
            "unauthorized",
            "The device rejected the saved token".to_string(),
        ),
        DeviceHttpError::Unreachable(message) => ("unreachable", message),
        other => ("error", other.to_string()),
    }
}

/// 解析端点；失败时给出快照用的 `(errorKind, message)`。直连设备连不上不在这里报：
/// 会退回手填地址，由随后的请求给出 `unreachable`。
async fn resolve_endpoint(
    directory: &Arc<DeviceDirectory>,
    id: &str,
) -> Result<DeviceEndpoint, (&'static str, String)> {
    directory.endpoint_or_manual(id).await.map_err(|error| {
        let is_ssh = directory
            .devices()
            .get(id)
            .is_some_and(|device| matches!(device.connection, DeviceConnection::Ssh { .. }));
        (
            if is_ssh { "ssh" } else { "error" },
            error.message().to_string(),
        )
    })
}

async fn device_info(
    directory: &Arc<DeviceDirectory>,
    id: &str,
) -> Result<(DeviceEndpoint, serde_json::Value), (&'static str, String)> {
    const PATH: &str = "/api/device/info";
    let mut endpoint = resolve_endpoint(directory, id).await?;
    let mut info = get_json(&endpoint, PATH, PANEL_TIMEOUT).await;
    if matches!(info, Err(DeviceHttpError::Unreachable(_))) {
        // 转发端口可能挂在一条已经断掉的 SSH 会话上：丢掉重建一次。
        directory.invalidate(id);
        endpoint = resolve_endpoint(directory, id).await?;
        info = get_json(&endpoint, PATH, PANEL_TIMEOUT).await;
    }
    info.map(|info| (endpoint, info)).map_err(http_error)
}

#[tauri::command]
pub async fn device_snapshot(
    id: String,
    directory: State<'_, Arc<DeviceDirectory>>,
) -> AppResult<DeviceSnapshot> {
    let (endpoint, info) = match device_info(directory.inner(), &id).await {
        Ok(found) => found,
        Err((kind, message)) => return Ok(DeviceSnapshot::failed(id, kind, message)),
    };

    let (environment, workspaces, sessions, launches) = tokio::join!(
        get_json(&endpoint, "/api/environment", PANEL_TIMEOUT),
        get_json(&endpoint, "/api/workspaces", PANEL_TIMEOUT),
        get_json(&endpoint, "/api/sessions", PANEL_TIMEOUT),
        get_json(&endpoint, "/api/launch-history?limit=50", PANEL_TIMEOUT),
    );
    Ok(DeviceSnapshot {
        device_id: id,
        online: true,
        error_kind: None,
        error: None,
        info: Some(info),
        environment: environment.ok(),
        workspaces: workspaces.ok(),
        sessions: sessions.ok(),
        launches: launches.ok(),
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeployProgress<'a> {
    device_id: &'a str,
    /// connect / detect / download / upload / install / start / token / verify / done
    step: &'a str,
    detail: Option<String>,
    /// 0..=1，仅 download / upload 有
    fraction: Option<f64>,
}

fn emit_progress(
    app: &AppHandle,
    device_id: &str,
    step: &str,
    detail: Option<String>,
    fraction: Option<f64>,
) {
    let _ = app.emit(
        DEVICE_DEPLOY_PROGRESS_EVENT,
        DeployProgress {
            device_id,
            step,
            detail,
            fraction,
        },
    );
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeployReport {
    pub platform: RemotePlatform,
    pub previous_version: Option<String>,
    pub version: String,
    pub manager: String,
    pub warnings: Vec<String>,
}

fn local_hostname() -> String {
    sysinfo::System::host_name().unwrap_or_else(|| "cc-panes-desktop".to_string())
}

/// 设置 → 设备与访问 → 本机卡片：主机名 / 操作系统 / 应用版本。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDeviceInfo {
    /// 给人看的机器名（macOS 取「电脑名称」，如「某某的MacBook Pro」；其余平台取主机名）。
    pub hostname: Option<String>,
    /// 操作系统（含版本，如 `macOS 15.5`；取不到时为 `std::env::consts::OS`）。
    pub os: String,
    /// 应用版本。
    pub version: String,
}

/// macOS 的「电脑名称」（系统设置 → 通用 → 关于本机 → 名称）；其余平台 / 取不到时 `None`。
#[cfg(target_os = "macos")]
fn friendly_computer_name() -> Option<String> {
    let output = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .current_dir("/")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!name.is_empty()).then_some(name)
}

#[cfg(not(target_os = "macos"))]
fn friendly_computer_name() -> Option<String> {
    None
}

/// 给人看的本机名（同 [`LocalDeviceInfo::hostname`]）。
fn local_display_name_opt() -> Option<String> {
    friendly_computer_name()
        .or_else(sysinfo::System::host_name)
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

/// 同上，取不到时用 [`local_hostname`] 的兜底名。
fn local_display_name() -> String {
    local_display_name_opt().unwrap_or_else(local_hostname)
}

#[tauri::command]
pub async fn get_local_device_info() -> AppResult<LocalDeviceInfo> {
    blocking(|| {
        let hostname = local_display_name_opt();
        let os = sysinfo::System::long_os_version()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| std::env::consts::OS.to_string());
        Ok(LocalDeviceInfo {
            hostname,
            os,
            version: APP_VERSION.to_string(),
        })
    })
    .await
}

/// 选服务端二进制：环境变量 > 与本机同平台时用随包的 cc-panes-web > 下载同版本发布包。
async fn resolve_server_binary(
    app: &AppHandle,
    device_id: &str,
    platform: &RemotePlatform,
) -> AppResult<PathBuf> {
    if let Ok(explicit) = std::env::var(SERVER_BINARY_ENV) {
        let path = PathBuf::from(explicit);
        if path.exists() {
            return Ok(path);
        }
    }
    if platform.os == std::env::consts::OS && platform.arch == std::env::consts::ARCH {
        let resource_dir = app.path().resource_dir().ok();
        if let Ok(path) = crate::services::resolve_web_binary(resource_dir.as_deref()) {
            return Ok(path);
        }
    }
    if platform.os != "linux" {
        return Err(AppError::from(format!(
            "No server build for {}-{}. Set {SERVER_BINARY_ENV} to a cc-panes-web binary built for that machine.",
            platform.os, platform.arch
        )));
    }

    let asset = format!(
        "cc-panes-web_{APP_VERSION}_{}.tar.gz",
        platform.asset_suffix()
    );
    let cache_dir = app
        .state::<Arc<AppPaths>>()
        .data_dir()
        .join("cache")
        .join("server-binaries");
    let target = cache_dir.join(&asset);
    if target.exists() {
        return Ok(target);
    }
    std::fs::create_dir_all(&cache_dir).map_err(|e| AppError::from(e.to_string()))?;

    let url = format!("{RELEASE_BASE}/v{APP_VERSION}/{asset}");
    emit_progress(app, device_id, "download", Some(asset.clone()), Some(0.0));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| AppError::from(e.to_string()))?;
    let expected_sha = client
        .get(format!("{url}.sha256"))
        .send()
        .await
        .and_then(|response| response.error_for_status())
        .map_err(|e| {
            AppError::from(format!(
                "Server build {asset} is not available for download ({e}). For unreleased builds set {SERVER_BINARY_ENV}."
            ))
        })?
        .text()
        .await
        .map_err(|e| AppError::from(e.to_string()))?
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();

    let mut response = client
        .get(&url)
        .send()
        .await
        .and_then(|response| response.error_for_status())
        .map_err(|e| AppError::from(format!("Failed to download {asset}: {e}")))?;
    let total = response.content_length();
    let mut bytes = Vec::with_capacity(total.unwrap_or(0) as usize);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| AppError::from(format!("Failed to download {asset}: {e}")))?
    {
        bytes.extend_from_slice(&chunk);
        if let Some(total) = total.filter(|total| *total > 0) {
            emit_progress(
                app,
                device_id,
                "download",
                Some(asset.clone()),
                Some(bytes.len() as f64 / total as f64),
            );
        }
    }
    use sha2::Digest;
    let actual: String = sha2::Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if actual != expected_sha {
        return Err(AppError::from(format!(
            "Checksum mismatch for {asset}; refusing to deploy it"
        )));
    }
    let partial = target.with_extension("partial");
    std::fs::write(&partial, &bytes).map_err(|e| AppError::from(e.to_string()))?;
    std::fs::rename(&partial, &target).map_err(|e| AppError::from(e.to_string()))?;
    Ok(target)
}

/// 部署 / 升级一台 SSH 设备上的 headless 服务端，并确保本机持有可用令牌。
#[tauri::command]
pub async fn device_deploy(
    id: String,
    app: AppHandle,
    service: State<'_, Arc<DeviceService>>,
    directory: State<'_, Arc<DeviceDirectory>>,
) -> AppResult<DeployReport> {
    let service = service.inner().clone();
    let device = service
        .get(&id)
        .ok_or_else(|| AppError::from(format!("Device {id} not found")))?;
    let DeviceConnection::Ssh {
        machine_id,
        remote_port,
    } = device.connection.clone()
    else {
        return Err(AppError::from(
            "Only SSH devices can be deployed from here; install cc-panes-web on that machine yourself.",
        ));
    };

    emit_progress(&app, &id, "connect", None, None);
    let (session, platform) = {
        let service = service.clone();
        let app = app.clone();
        let id = id.clone();
        blocking(move || {
            let machine = service
                .ssh_machines()
                .get(&machine_id)
                .ok_or_else(|| anyhow::anyhow!("SSH machine {machine_id} no longer exists"))?;
            let session = service.ssh_connection().connect_machine(&machine)?;
            emit_progress(&app, &id, "detect", None, None);
            let platform = device_deploy::probe_platform(&session)?;
            Ok((session, platform))
        })
        .await?
    };

    let binary = resolve_server_binary(&app, &id, &platform).await?;

    let outcome = {
        let app = app.clone();
        let id = id.clone();
        let platform = platform.clone();
        blocking(move || {
            emit_progress(&app, &id, "upload", None, Some(0.0));
            device_deploy::upload_binary(&session, &platform, &binary, |sent, total| {
                if total > 0 {
                    emit_progress(&app, &id, "upload", None, Some(sent as f64 / total as f64));
                }
            })?;
            emit_progress(&app, &id, "install", None, None);
            let outcome = device_deploy::install_service(&session, &platform, remote_port)?;
            emit_progress(&app, &id, "start", None, None);
            if let Err(error) =
                device_deploy::wait_until_listening(&session, remote_port, Duration::from_secs(20))
            {
                let logs = device_deploy::recent_logs(&session, &platform);
                anyhow::bail!("{error}\n{logs}");
            }
            Ok((session, outcome))
        })
        .await?
    };
    let (session, install) = outcome;

    // 令牌：已有且可用就沿用，否则在服务器上新建一个。
    emit_progress(&app, &id, "token", None, None);
    directory.invalidate(&id);
    // 直接走 DeviceService（这里只有 SSH 设备）：刚写入的新令牌必须立即生效，
    // 不能并入设备面板轮询正在进行的解析。
    let resolve = || {
        let service = service.clone();
        let id = id.clone();
        blocking(move || service.endpoint(&id))
    };
    let endpoint = resolve().await?;
    let token_ok = endpoint.token.is_some()
        && get_json(&endpoint, "/api/device/info", DEPLOY_CHECK_TIMEOUT)
            .await
            .is_ok();
    if !token_ok {
        let service = service.clone();
        let platform = platform.clone();
        let id = id.clone();
        blocking(move || {
            let token = device_deploy::create_remote_token(&session, &platform, &local_hostname())?;
            service.set_token(&id, &token)
        })
        .await?;
    }

    emit_progress(&app, &id, "verify", None, None);
    let endpoint = resolve().await?;
    let info = get_json(&endpoint, "/api/device/info", DEPLOY_CHECK_TIMEOUT)
        .await
        .map_err(|error| {
            AppError::from(format!(
                "Deployed, but the server is not answering: {error}"
            ))
        })?;
    let version = info
        .get("appVersion")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string();
    emit_progress(&app, &id, "done", Some(version.clone()), None);

    Ok(DeployReport {
        previous_version: platform.installed_version.clone(),
        platform,
        version,
        manager: install.manager,
        warnings: install.warnings,
    })
}

// ---------------------------------------------------------------------------
// 本机作为被连接方（阶段 4）：允许其他电脑上的 CC-Panes 凭配对码连进来
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingInfo {
    pub code: String,
    pub expires_at: String,
    /// 对方在「添加设备 → 直连」里可填的地址，Tailscale 优先
    pub addresses: Vec<String>,
}

fn local_addresses(port: u16) -> Vec<String> {
    let mut addresses = Vec::new();
    let tailscale = crate::services::detect_tailscale();
    for ip in tailscale
        .tailscale_ips
        .iter()
        .filter(|ip| !ip.contains(':'))
    {
        addresses.push(format!("http://{ip}:{port}"));
    }
    let networks = sysinfo::Networks::new_with_refreshed_list();
    for data in networks.values() {
        for network in data.ip_networks() {
            let ip = network.addr;
            if ip.is_loopback() || !ip.is_ipv4() {
                continue;
            }
            let url = format!("http://{ip}:{port}");
            if !addresses.contains(&url) {
                addresses.push(url);
            }
        }
    }
    addresses
}

/// 生成一次性配对码。需要先在设置里打开「允许其他设备连接」，Web 服务才会监听局域网。
/// `token_ttl_days`：兑换出的令牌有效期；不传 = 默认 90 天，`0` = 永不过期。
#[tauri::command]
pub async fn device_access_pairing_start(
    tokens: State<'_, Arc<DeviceTokenService>>,
    settings: State<'_, Arc<cc_panes_core::services::SettingsService>>,
    token_ttl_days: Option<u32>,
) -> AppResult<PairingInfo> {
    let web_access = settings.get_settings().web_access;
    if !web_access.allow_devices {
        return Err(AppError::from(
            "Turn on \"Allow other devices\" in Web access settings first",
        ));
    }
    if !web_access.enabled {
        return Err(AppError::from(
            "The Web access server is turned off; enable it so other devices can reach this computer",
        ));
    }
    let tokens = tokens.inner().clone();
    blocking(move || {
        let ttl = match token_ttl_days {
            None => Some(cc_panes_core::services::DEFAULT_DEVICE_TOKEN_TTL_DAYS),
            Some(0) => None,
            Some(days) => Some(days.min(3650)),
        };
        let (code, expires_at) = tokens.create_pairing_code_with_ttl(ttl)?;
        Ok(PairingInfo {
            code,
            expires_at: expires_at.to_rfc3339(),
            addresses: local_addresses(web_access.port),
        })
    })
    .await
}

#[tauri::command]
pub async fn device_access_pairing_cancel(
    tokens: State<'_, Arc<DeviceTokenService>>,
) -> AppResult<()> {
    let tokens = tokens.inner().clone();
    blocking(move || tokens.cancel_pairing()).await
}

/// 哪些设备可以访问本机（不含令牌明文与摘要），附最后在线时间 / IP / 过期状态。
#[tauri::command]
pub async fn device_access_list(
    tokens: State<'_, Arc<DeviceTokenService>>,
) -> AppResult<Vec<cc_panes_core::services::DeviceAccessEntry>> {
    let tokens = tokens.inner().clone();
    blocking(move || Ok(tokens.list_entries())).await
}

#[tauri::command]
pub async fn device_access_revoke(
    id: String,
    tokens: State<'_, Arc<DeviceTokenService>>,
) -> AppResult<()> {
    let tokens = tokens.inner().clone();
    blocking(move || tokens.revoke(&id).map(|_| ())).await
}

/// 本机作为连接方：用对方给出的配对码换令牌，并把对方添加为直连设备。
#[tauri::command]
pub async fn device_pair(
    name: String,
    base_url: String,
    code: String,
    service: State<'_, Arc<DeviceService>>,
) -> AppResult<DeviceSummary> {
    let base_url = base_url.trim().trim_end_matches('/').to_string();
    // 首次连接可能很慢（例如 Tailscale 冷启动）：只受总超时约束，不用共享客户端的 3 秒连接超时。
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(PAIR_TIMEOUT)
        .build()
        .map_err(|error| AppError::from(error.to_string()))?;
    let response = client
        .post(format!("{base_url}/api/device/pair"))
        .json(&serde_json::json!({ "code": code.trim(), "name": local_hostname() }))
        .send()
        .await
        .map_err(|error| AppError::from(format!("Cannot reach {base_url}: {error}")))?;
    let status = response.status();
    if !status.is_success() {
        let raw = response.text().await.unwrap_or_default();
        // 新版回 `{code,message}`，老版本是纯文本。
        let body = serde_json::from_str::<serde_json::Value>(&raw)
            .ok()
            .and_then(|json| json.get("message")?.as_str().map(str::to_string))
            .unwrap_or(raw);
        return Err(AppError::from(match status.as_u16() {
            401 => "Pairing code is wrong or has expired".to_string(),
            403 => format!("The other computer refused the connection: {body}"),
            404 => "The other computer runs an older CC-Panes without device pairing".to_string(),
            code => format!("Pairing failed (HTTP {code}): {body}"),
        }));
    }
    // 0.12.22 之前没有配对接口，老版本对未知 /api 路径回 SPA 的 HTML，而不是 404。
    let json: serde_json::Value = response.json().await.map_err(|_| {
        AppError::from(
            "The other computer runs an older CC-Panes without device pairing (needs 0.12.22 or later)",
        )
    })?;
    let token = json
        .get("token")
        .and_then(|value| value.as_str())
        .ok_or_else(|| AppError::from("Pairing response did not include a token"))?
        .to_string();
    let display_name = if name.trim().is_empty() {
        json.get("hostname")
            .and_then(|value| value.as_str())
            .unwrap_or("device")
            .to_string()
    } else {
        name
    };
    let service = service.inner().clone();
    blocking(move || {
        let device = service.add(DeviceAddRequest {
            name: display_name,
            connection: DeviceConnection::Direct { base_url },
            token: Some(token),
        })?;
        service
            .summary(&device.id)
            .ok_or_else(|| anyhow::anyhow!("device vanished after add"))
    })
    .await
}

#[cfg(test)]
#[path = "device_commands_tests.rs"]
mod tests;
