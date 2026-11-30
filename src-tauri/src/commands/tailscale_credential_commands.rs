//! 设置 → 设备与访问 → Tailscale 凭证管理。全部命令仅桌面端 IPC 可达（没有对应的 Web 路由），
//! 且每条都先核对用户**已保存**的凭证管理层级：默认「不管理」时除查询状态和清除外一律拒绝。

use std::sync::Arc;

use crate::services::{
    tailscale_login_interactive, tailscale_login_with_key, SettingsService, TailnetOverview,
    TailscaleApi, TailscaleCredentialKind, TailscaleCredentialService, TailscaleCredentialStatus,
    TailscaleLoginStatus, TailscaleServeError,
};
use crate::utils::{AppError, AppResult};
use cc_panes_core::models::settings::TailscaleCredentialMode;
use serde::Serialize;
use tauri::State;
use tracing::{debug, info};

/// 成功给出结果，失败给出分类后的原因（前端按 kind 显示文案）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TailscaleOutcome<T> {
    pub value: Option<T>,
    pub error: Option<TailscaleServeError>,
}

impl<T> From<Result<T, TailscaleServeError>> for TailscaleOutcome<T> {
    fn from(result: Result<T, TailscaleServeError>) -> Self {
        match result {
            Ok(value) => Self {
                value: Some(value),
                error: None,
            },
            Err(error) => Self {
                value: None,
                error: Some(error),
            },
        }
    }
}

/// 钥匙串读写和 `tailscale up` 都可能阻塞（系统授权框 / 子进程），不能占着 IPC 线程。
async fn blocking<T, F>(task: F) -> AppResult<TailscaleOutcome<T>>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, TailscaleServeError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map(TailscaleOutcome::from)
        .map_err(|error| AppError::from(error.to_string()))
}

fn saved_mode(settings: &SettingsService) -> TailscaleCredentialMode {
    settings.get_settings().web_access.tailscale_credential_mode
}

/// 每种密钥只在它对应的层级下可保存 / 使用。
fn mode_for(kind: TailscaleCredentialKind) -> TailscaleCredentialMode {
    match kind {
        TailscaleCredentialKind::AuthKey => TailscaleCredentialMode::AuthKey,
        TailscaleCredentialKind::ApiToken => TailscaleCredentialMode::Api,
    }
}

fn require_mode(
    settings: &SettingsService,
    wanted: TailscaleCredentialMode,
) -> Result<(), TailscaleServeError> {
    if saved_mode(settings) == wanted {
        Ok(())
    } else {
        Err(TailscaleServeError::ManagementDisabled)
    }
}

/// 钥匙串是否可用、两种密钥是否已保存。只回布尔值，从不回密钥本身。
#[tauri::command]
pub async fn tailscale_credentials_get_status(
    credentials: State<'_, Arc<TailscaleCredentialService>>,
) -> AppResult<TailscaleCredentialStatus> {
    let credentials = credentials.inner().clone();
    tauri::async_runtime::spawn_blocking(move || credentials.status())
        .await
        .map_err(|error| AppError::from(error.to_string()))
}

#[tauri::command]
pub async fn tailscale_credential_save(
    kind: TailscaleCredentialKind,
    value: String,
    settings: State<'_, Arc<SettingsService>>,
    credentials: State<'_, Arc<TailscaleCredentialService>>,
) -> AppResult<TailscaleOutcome<TailscaleCredentialStatus>> {
    debug!(?kind, "cmd::tailscale_credential_save");
    if let Err(error) = require_mode(&settings, mode_for(kind)) {
        return Ok(Err(error).into());
    }
    let credentials = credentials.inner().clone();
    blocking(move || {
        credentials.save(kind, &value)?;
        info!(?kind, "tailscale credential saved to system keychain");
        Ok(credentials.status())
    })
    .await
}

/// 清除不看层级：用户改回「不管理」后也要能删掉以前存的密钥。
#[tauri::command]
pub async fn tailscale_credential_clear(
    kind: TailscaleCredentialKind,
    credentials: State<'_, Arc<TailscaleCredentialService>>,
) -> AppResult<TailscaleOutcome<TailscaleCredentialStatus>> {
    debug!(?kind, "cmd::tailscale_credential_clear");
    let credentials = credentials.inner().clone();
    blocking(move || {
        credentials.clear(kind)?;
        info!(?kind, "tailscale credential removed from system keychain");
        Ok(credentials.status())
    })
    .await
}

/// 用户点击「登录 / 连接」才执行。按已保存的层级决定怎么登录本机。
#[tauri::command]
pub async fn tailscale_login(
    settings: State<'_, Arc<SettingsService>>,
    credentials: State<'_, Arc<TailscaleCredentialService>>,
) -> AppResult<TailscaleOutcome<TailscaleLoginStatus>> {
    let mode = saved_mode(&settings);
    info!(?mode, "user requested tailscale login");
    let credentials = credentials.inner().clone();
    match mode {
        TailscaleCredentialMode::None => Ok(Err(TailscaleServeError::ManagementDisabled).into()),
        TailscaleCredentialMode::Guided => blocking(tailscale_login_interactive).await,
        TailscaleCredentialMode::AuthKey => {
            blocking(move || {
                let key = credentials.require(TailscaleCredentialKind::AuthKey)?;
                tailscale_login_with_key(&key)
            })
            .await
        }
        TailscaleCredentialMode::Api => {
            let api = match api_client(credentials).await? {
                Ok(api) => api,
                Err(error) => return Ok(Err(error).into()),
            };
            let key = match api.create_login_key().await {
                Ok(key) => key,
                Err(error) => return Ok(Err(error).into()),
            };
            blocking(move || tailscale_login_with_key(&key)).await
        }
    }
}

async fn api_client(
    credentials: Arc<TailscaleCredentialService>,
) -> AppResult<Result<TailscaleApi, TailscaleServeError>> {
    tauri::async_runtime::spawn_blocking(move || {
        let token = credentials.require(TailscaleCredentialKind::ApiToken)?;
        TailscaleApi::new(token)
    })
    .await
    .map_err(|error| AppError::from(error.to_string()))
}

/// API 层级的三条命令共用：核对层级 → 取令牌 → 执行 → 回最新的 tailnet 概览。
async fn with_api<F, Fut>(
    settings: &SettingsService,
    credentials: Arc<TailscaleCredentialService>,
    action: F,
) -> AppResult<TailscaleOutcome<TailnetOverview>>
where
    F: FnOnce(Arc<TailscaleApi>) -> Fut,
    Fut: std::future::Future<Output = Result<(), TailscaleServeError>>,
{
    if let Err(error) = require_mode(settings, TailscaleCredentialMode::Api) {
        return Ok(Err(error).into());
    }
    let api = match api_client(credentials).await? {
        Ok(api) => Arc::new(api),
        Err(error) => return Ok(Err(error).into()),
    };
    if let Err(error) = action(api.clone()).await {
        return Ok(Err(error).into());
    }
    Ok(api.overview().await.into())
}

/// tailnet 设备列表 + HTTPS 是否已开启。
#[tauri::command]
pub async fn tailscale_tailnet_overview(
    settings: State<'_, Arc<SettingsService>>,
    credentials: State<'_, Arc<TailscaleCredentialService>>,
) -> AppResult<TailscaleOutcome<TailnetOverview>> {
    debug!("cmd::tailscale_tailnet_overview");
    with_api(&settings, credentials.inner().clone(), |_| async { Ok(()) }).await
}

/// 为整个 tailnet 开启 HTTPS 证书（Tailscale Serve 的前提）。用户点击才执行。
#[tauri::command]
pub async fn tailscale_tailnet_enable_https(
    settings: State<'_, Arc<SettingsService>>,
    credentials: State<'_, Arc<TailscaleCredentialService>>,
) -> AppResult<TailscaleOutcome<TailnetOverview>> {
    info!("user requested enabling HTTPS for the tailnet");
    with_api(&settings, credentials.inner().clone(), |api| async move {
        api.enable_https().await
    })
    .await
}

/// 批准一台等待审批的设备加入 tailnet。用户点击才执行。
#[tauri::command]
pub async fn tailscale_tailnet_authorize_device(
    device_id: String,
    settings: State<'_, Arc<SettingsService>>,
    credentials: State<'_, Arc<TailscaleCredentialService>>,
) -> AppResult<TailscaleOutcome<TailnetOverview>> {
    info!(device_id = %device_id, "user requested authorizing a tailnet device");
    with_api(&settings, credentials.inner().clone(), |api| async move {
        api.authorize_device(&device_id).await
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_key_type_is_tied_to_its_own_tier() {
        assert_eq!(
            mode_for(TailscaleCredentialKind::AuthKey),
            TailscaleCredentialMode::AuthKey
        );
        assert_eq!(
            mode_for(TailscaleCredentialKind::ApiToken),
            TailscaleCredentialMode::Api
        );
    }

    #[test]
    fn outcome_serializes_error_kind_for_the_frontend() {
        let outcome: TailscaleOutcome<TailscaleLoginStatus> =
            Err(TailscaleServeError::ManagementDisabled).into();
        assert_eq!(
            serde_json::to_value(&outcome).expect("json"),
            serde_json::json!({ "value": null, "error": { "kind": "managementDisabled" } })
        );
        let unauthorized: TailscaleOutcome<TailscaleLoginStatus> =
            Err(TailscaleServeError::ApiUnauthorized { status: 401 }).into();
        assert_eq!(
            serde_json::to_value(&unauthorized).expect("json")["error"],
            serde_json::json!({ "kind": "apiUnauthorized", "status": 401 })
        );
    }
}
