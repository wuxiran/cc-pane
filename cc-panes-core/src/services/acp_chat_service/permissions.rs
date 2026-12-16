//! Keep approval requests retryable until their reply was written successfully.
//! User replies and cancellation share one response gate, so only one outcome
//! can be sent for a request even when they race.

use crate::utils::{AppError, AppResult};
use serde_json::{json, Value};
use std::{collections::HashMap, future::Future};
use tokio::sync::Mutex;

#[derive(Default)]
pub(super) struct PendingPermissions {
    requests: Mutex<HashMap<String, Value>>,
    /// requestKey → 请求里的 toolCallId（IM 审批按钮点按时据此核对是不是同一个请求）。
    tool_calls: Mutex<HashMap<String, Option<String>>>,
    /// True from the cancellation fence until the next admitted prompt.
    responding: Mutex<bool>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PermissionResolution {
    Pending,
    Approved,
    Cancelled,
}

impl PendingPermissions {
    pub(super) async fn begin_turn(&self) {
        *self.responding.lock().await = false;
        // A new prompt starts a new ACP turn. Any unresolved approval from the
        // previous turn must not be selectable in the new one.
        self.requests.lock().await.clear();
        self.tool_calls.lock().await.clear();
    }

    /// Registration, automatic replies and cancellation share one fence. A
    /// request that was already on the wire when Stop was pressed is cancelled
    /// on arrival, even when its tool kind would normally be approved.
    pub(super) async fn register<F, Fut>(
        &self,
        key: String,
        id: Value,
        auto_outcome: Option<Value>,
        reply: F,
    ) -> AppResult<PermissionResolution>
    where
        F: FnOnce(Value, Value) -> Fut,
        Fut: Future<Output = AppResult<()>>,
    {
        let cancelling = self.responding.lock().await;
        self.requests.lock().await.insert(key.clone(), id.clone());
        let (outcome, resolution) = if *cancelling {
            (
                json!({"outcome": {"outcome": "cancelled"}}),
                PermissionResolution::Cancelled,
            )
        } else if let Some(outcome) = auto_outcome {
            (outcome, PermissionResolution::Approved)
        } else {
            return Ok(PermissionResolution::Pending);
        };
        reply(id, outcome).await?;
        self.requests.lock().await.remove(&key);
        Ok(resolution)
    }

    /// 仍在等待用户处理的权限请求数（移动桥 chat 列表用）。
    pub(super) async fn pending_count(&self) -> usize {
        self.requests.lock().await.len()
    }

    #[cfg(test)]
    async fn insert(&self, key: String, id: Value) {
        self.requests.lock().await.insert(key, id);
    }

    pub(super) async fn clear(&self) {
        self.requests.lock().await.clear();
        self.tool_calls.lock().await.clear();
    }

    /// 记下仍在等待的请求属于哪个 toolCall。
    pub(super) async fn bind_tool_call(&self, key: &str, tool_call_id: Option<String>) {
        self.tool_calls
            .lock()
            .await
            .insert(key.to_string(), tool_call_id);
    }

    /// 仍在等待时返回 `Some(toolCallId)`；已处理 / 已取消返回 None。
    pub(super) async fn pending_tool_call(&self, key: &str) -> Option<Option<String>> {
        if !self.requests.lock().await.contains_key(key) {
            return None;
        }
        Some(self.tool_calls.lock().await.get(key).cloned().flatten())
    }

    pub(super) async fn respond<F, Fut>(&self, key: &str, reply: F) -> AppResult<()>
    where
        F: FnOnce(Value, bool) -> Fut,
        Fut: Future<Output = AppResult<()>>,
    {
        let cancelling = self.responding.lock().await;
        let id = self
            .requests
            .lock()
            .await
            .get(key)
            .cloned()
            .ok_or_else(|| {
                AppError::coded(
                    "ACP_PERMISSION_NOT_PENDING",
                    "ACP permission request is no longer pending",
                )
            })?;
        reply(id, *cancelling).await?;
        self.requests.lock().await.remove(key);
        Ok(())
    }

    pub(super) async fn cancel_all<F, Fut>(&self, mut reply: F) -> Vec<AppError>
    where
        F: FnMut(Value) -> Fut,
        Fut: Future<Output = AppResult<()>>,
    {
        let mut cancelling = self.responding.lock().await;
        *cancelling = true;
        let pending = self.requests.lock().await.clone();
        let mut errors = Vec::new();
        for (key, id) in pending {
            match reply(id).await {
                Ok(()) => {
                    self.requests.lock().await.remove(&key);
                }
                Err(error) => errors.push(error),
            }
        }
        errors
    }
}

#[cfg(test)]
#[path = "permissions_tests.rs"]
mod tests;
