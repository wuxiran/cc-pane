//! `GET /api/orchestrator/snapshot`（docs/123 §4.5）。
//!
//! control 不重放；桌面在 `uiProviderWelcome` 之后拉一次快照补齐断线期间错过的东西。
//! 每个列表都可缺省：旧 daemon 不给的字段按空处理。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::HostRole;

/// daemon 私有 API 上的路由。
pub const ORCHESTRATOR_SNAPSHOT_PATH: &str = cc_panes_core::services::ORCHESTRATOR_SNAPSHOT_PATH;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorSnapshot {
    pub protocol: u32,
    pub host: OrchestratorHostState,
    /// 活跃工作流。桌面对每个发一次本地 `workflow-changed`，前端照常重查。
    #[serde(default)]
    pub workflows: Vec<WorkflowStamp>,
    /// 待播报的启动（launch outbox，§6.3）。桌面逐条走 `orchestrator-launch-task` 监听。
    #[serde(default)]
    pub pending_launches: Vec<PendingLaunch>,
    /// 无桌面期间积下的通知摘要（Q5，按 dedupeKey 保留最近 N 条）。
    #[serde(default)]
    pub pending_notifications: Vec<NotificationDigest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorHostState {
    pub role: HostRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// 宿主监听的生命周期（`stopped` / `starting` / `ready` / `draining` …）。
    pub lifecycle: String,
}

impl OrchestratorHostState {
    /// daemon 不是宿主（S8 之前恒为此值）。
    pub fn vacant() -> Self {
        Self {
            role: HostRole::Vacant,
            epoch: None,
            port: None,
            lifecycle: "stopped".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowStamp {
    pub id: String,
    pub updated_at: String,
}

/// outbox 里的一条启动。`payload` 是 `OrchestratorLaunchEvent` 序列化后的原样 JSON，
/// 桌面按 `orchestrator-launch-task` 事件原样转给前端；前端按 `sessionId` 去重。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingLaunch {
    pub session_id: String,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationDigest {
    pub dedupe_key: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// 同一 dedupeKey 被合并的次数。
    #[serde(default = "one")]
    pub count: u32,
    pub last_at_ms: u64,
}

fn one() -> u32 {
    1
}
