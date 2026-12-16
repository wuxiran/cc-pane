//! `OrchestratorService::retry_dispatched_task`（docs/123 S6 第三片从 `dispatch_retry.rs` 拆出）：
//! 宿主侧经本机 HTTP 走 `RETRY_PATH` 重试派发，跟着组合根 `OrchestratorService` 留在 src-tauri；
//! 路由 handler、`RetryGate` 与重试参数推导在 `dispatch_retry.rs`。
use super::*;
use dispatch_retry::{RetryRequest, RETRY_PATH};
use serde_json::Value;
use std::time::Duration;

impl OrchestratorService {
    pub async fn retry_dispatched_task(&self, binding_id: &str) -> Result<TaskBinding, String> {
        let running = self
            .cancel_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|cancel| !*cancel.borrow());
        let port = ready_port(&self.status(), running)?;
        // Enter through HTTP so the request runs on the dispatcher runtime and
        // participates in its existing graceful-shutdown request drain. Never
        // drop a dispatch future while a blocking PTY create can still complete.
        let response = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .build()
            .map_err(|e| e.to_string())?
            .post(format!("http://127.0.0.1:{port}{RETRY_PATH}"))
            .bearer_auth(self.token())
            .json(&RetryRequest {
                binding_id: binding_id.to_owned(),
            })
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = response.status();
        let body: Value = response.json().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(body
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Task retry failed")
                .to_string());
        }
        serde_json::from_value(body).map_err(|e| e.to_string())
    }
}

fn ready_port(status: &OrchestratorStatus, running: bool) -> Result<u16, String> {
    if !running || status.lifecycle != OrchestratorLifecycle::Ready {
        return Err("Task dispatcher is not ready".into());
    }
    status
        .port
        .ok_or_else(|| "Task dispatcher has no listening port".into())
}

#[cfg(test)]
#[path = "dispatch_retry_client_tests.rs"]
mod tests;
