use crate::services::{McpMarketResult, McpMarketService};
use crate::utils::AppResult;
use cc_panes_core::models::shared_mcp::{
    SharedMcpConfig, SharedMcpServerConfig, SharedMcpServerInfo,
};
use cc_panes_core::services::mcp_hub::{HubServerStatus, HUB_PATH};
use cc_panes_core::services::{McpHubService, SharedMcpService};
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub fn get_shared_mcp_config(
    service: State<'_, Arc<SharedMcpService>>,
) -> AppResult<SharedMcpConfig> {
    Ok(service.get_config())
}

#[tauri::command]
pub fn get_shared_mcp_status(
    service: State<'_, Arc<SharedMcpService>>,
) -> AppResult<Vec<SharedMcpServerInfo>> {
    Ok(service.get_all_status())
}

/// 资源库 Hub 卡片（docs/113）：端点地址（不含令牌）+ 每台共享服务器在 hub 里的情况。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpHubStatus {
    /// orchestrator 未运行时为 None——此时 hub 投递的会话回退直连。
    pub endpoint: Option<String>,
    pub servers: Vec<HubServerStatus>,
}

#[tauri::command]
pub async fn get_mcp_hub_status(
    hub: State<'_, Arc<McpHubService>>,
    orchestrator: State<'_, Arc<crate::services::OrchestratorService>>,
) -> AppResult<McpHubStatus> {
    let endpoint = orchestrator
        .port()
        .map(|port| format!("http://127.0.0.1:{port}{HUB_PATH}"));
    Ok(McpHubStatus {
        endpoint,
        servers: hub.status().await,
    })
}

#[tauri::command]
pub fn upsert_shared_mcp_server(
    name: String,
    config: SharedMcpServerConfig,
    service: State<'_, Arc<SharedMcpService>>,
) -> AppResult<()> {
    service.upsert_server(&name, config).map_err(|e| e.into())
}

#[tauri::command]
pub fn remove_shared_mcp_server(
    name: String,
    service: State<'_, Arc<SharedMcpService>>,
) -> AppResult<()> {
    service.remove_server(&name).map_err(|e| e.into())
}

#[tauri::command]
pub fn start_shared_mcp_server(
    name: String,
    service: State<'_, Arc<SharedMcpService>>,
) -> AppResult<()> {
    service.start_server(&name).map_err(|e| e.into())
}

#[tauri::command]
pub fn stop_shared_mcp_server(
    name: String,
    service: State<'_, Arc<SharedMcpService>>,
) -> AppResult<()> {
    service.try_stop_server(&name).map_err(|e| e.into())
}

#[tauri::command]
pub fn restart_shared_mcp_server(
    name: String,
    service: State<'_, Arc<SharedMcpService>>,
) -> AppResult<()> {
    service.restart_server(&name).map_err(|e| e.into())
}

#[tauri::command]
pub fn update_shared_mcp_global_config(
    port_range_start: u16,
    port_range_end: u16,
    health_check_interval_secs: u64,
    max_restarts: u32,
    service: State<'_, Arc<SharedMcpService>>,
) -> AppResult<()> {
    service
        .update_global_config(
            port_range_start,
            port_range_end,
            health_check_interval_secs,
            max_restarts,
        )
        .map_err(|e| e.into())
}

#[tauri::command]
pub fn list_agent_mcp_servers(
    service: State<'_, Arc<SharedMcpService>>,
) -> AppResult<Vec<cc_panes_core::services::AgentMcpServer>> {
    service.list_agent_servers().map_err(|e| e.into())
}

#[tauri::command]
pub fn import_agent_mcp_server(
    name: String,
    service: State<'_, Arc<SharedMcpService>>,
) -> AppResult<()> {
    service.import_agent_server(&name).map_err(|e| e.into())
}

#[tauri::command]
pub fn import_shared_mcp_from_claude(
    service: State<'_, Arc<SharedMcpService>>,
) -> AppResult<Vec<String>> {
    service.import_from_claude_json().map_err(|e| e.into())
}

/// 发现市场：精选 + 热门快照，有查询词时再搜官方 Registry。空查询不联网。
#[tauri::command]
pub async fn search_mcp_market(
    query: String,
    service: State<'_, Arc<McpMarketService>>,
) -> AppResult<McpMarketResult> {
    Ok(service.search(&query).await)
}

/// 市场图标的 data URL；拿不到时返回 None，页面显示首字母。
#[tauri::command]
pub async fn get_mcp_market_icon(
    url: String,
    service: State<'_, Arc<McpMarketService>>,
) -> AppResult<Option<String>> {
    service.icon(&url).await
}
