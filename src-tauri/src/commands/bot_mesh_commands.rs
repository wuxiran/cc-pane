//! Bot 组网（docs/112 §5）桌面命令：联系人、对端管理、发消息、远程权限。
use std::sync::Arc;

use cc_panes_core::models::{DeviceSummary, MeshAddressSource};
use cc_panes_core::services::remote_terminal::RemoteSessionRouter;
use cc_panes_core::services::DeviceService;
use tauri::{AppHandle, Manager, State};

use crate::services::bot_mesh::discovery::DiscoveryReport;
use crate::services::bot_mesh::outbound::{SendRequest, Sender};
use crate::services::bot_mesh::peers::{self, MeshPeerView};
use crate::services::bot_mesh::{ContactsView, OutboxEntry, RemotePatch, SharedBot};
use crate::services::{AcpChatService, BotMeshService};
use crate::utils::{AppError, AppResult};

type Mesh<'a> = State<'a, Arc<BotMeshService>>;

#[tauri::command]
pub async fn mesh_contacts(mesh: Mesh<'_>, refresh: Option<bool>) -> AppResult<ContactsView> {
    Ok(mesh.inner().contacts(refresh.unwrap_or(false), true).await)
}

#[tauri::command]
pub async fn mesh_peers(mesh: Mesh<'_>) -> AppResult<Vec<MeshPeerView>> {
    let mesh = mesh.inner().clone();
    tauri::async_runtime::spawn_blocking(move || mesh.peers().list())
        .await
        .map_err(|e| AppError::from(e.to_string()))
}

#[tauri::command]
pub async fn mesh_discover(mesh: Mesh<'_>) -> AppResult<DiscoveryReport> {
    Ok(mesh.inner().discover().await)
}

/// 用对方的配对码互联（复用 docs/111 `device_pair`），并记下对方实例 id。
///
/// 配对时用的地址成为设备的 base_url，[`peers::PeerDirectory::record`] 把它记为
/// **手填**来源——用户亲手输入了配对码，这个地址算确认过。`source` 只是界面
/// 的来路提示（从发现列表点选），不再影响信任级别。
#[tauri::command]
pub async fn mesh_pair_peer(
    mesh: Mesh<'_>,
    devices: State<'_, Arc<DeviceService>>,
    name: String,
    base_url: String,
    code: String,
    source: Option<MeshAddressSource>,
) -> AppResult<DeviceSummary> {
    let summary = crate::commands::device_pair(name, base_url, code, devices).await?;
    let mesh = mesh.inner().clone();
    let device_id = summary.device.id.clone();
    let _ = source;
    if let Ok(endpoint) = mesh.peers().endpoint(&device_id).await {
        if let Ok(info) = peers::peer_get(&endpoint, "/api/device/info").await {
            mesh.peers().remember_identity(&device_id, &info);
        }
    }
    Ok(summary)
}

/// 用户确认「发现到的这个地址属于该电脑」（实例 id 对上的候选）。之后连它仍要过
/// 持有证明，对端答不出就不带令牌。
#[tauri::command]
pub async fn mesh_confirm_peer_address(
    mesh: Mesh<'_>,
    device_id: String,
    url: String,
    source: MeshAddressSource,
) -> AppResult<()> {
    mesh.peers().confirm_address(&device_id, &url, source)?;
    mesh.invalidate_contacts(&device_id);
    Ok(())
}

#[tauri::command]
pub async fn mesh_remove_peer(
    mesh: Mesh<'_>,
    devices: State<'_, Arc<DeviceService>>,
    router: State<'_, Arc<RemoteSessionRouter>>,
    device_id: String,
) -> AppResult<()> {
    mesh.peers().forget(&device_id);
    mesh.invalidate_contacts(&device_id);
    crate::commands::device_remove(device_id, devices, router).await
}

#[tauri::command]
pub async fn mesh_send(
    mesh: Mesh<'_>,
    device_id: String,
    bot_id: String,
    text: String,
) -> AppResult<OutboxEntry> {
    let request = SendRequest {
        device_id: Some(device_id),
        bot_id,
        text,
        prompt_id: None,
    };
    let sender = Sender {
        label: "desktop".to_string(),
        caller_bot: None,
        agent: false,
    };
    mesh.inner().send(request, sender).await
}

#[tauri::command]
pub async fn mesh_outbox(mesh: Mesh<'_>) -> AppResult<Vec<OutboxEntry>> {
    Ok(mesh.outbox())
}

#[tauri::command]
pub async fn mesh_clear_outbox(mesh: Mesh<'_>, id: String) -> AppResult<()> {
    mesh.clear_outbox_entry(&id);
    Ok(())
}

#[tauri::command]
pub async fn mesh_respond_permission(
    mesh: Mesh<'_>,
    device_id: String,
    bot_id: String,
    request_key: String,
    option_id: Option<String>,
) -> AppResult<()> {
    mesh.respond_permission(&device_id, &bot_id, request_key, option_id)
        .await
}

#[tauri::command]
pub async fn mesh_set_bot_remote(
    mesh: Mesh<'_>,
    bot_id: String,
    patch: RemotePatch,
) -> AppResult<SharedBot> {
    mesh.update_remote_settings(&bot_id, patch).await
}

/// 移动桥事件环只在 Web 访问开启时记录（关着时没有任何读者，环纯属开销）。
pub fn sync_acp_event_log(app: &AppHandle) {
    let enabled = app
        .try_state::<Arc<crate::services::SettingsService>>()
        .map(|settings| settings.get_settings().web_access.enabled);
    if let (Some(enabled), Some(acp)) = (enabled, app.try_state::<Arc<AcpChatService>>()) {
        acp.set_event_log_enabled(enabled);
    }
}

/// Web 访问设置变化后对齐 mDNS 广播与移动桥事件环（服务尚未就绪时静默跳过）。
pub fn sync_mesh_advertisement(app: &AppHandle) {
    sync_acp_event_log(app);
    if let Some(mesh) = app.try_state::<Arc<BotMeshService>>() {
        let mesh = mesh.inner().clone();
        tauri::async_runtime::spawn_blocking(move || mesh.sync_advertisement());
    }
}
