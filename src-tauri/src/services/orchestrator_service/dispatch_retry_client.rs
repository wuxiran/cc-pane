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
mod tests {
    use super::*;
    use serde_json::json;

    fn failed_binding() -> TaskBinding {
        serde_json::from_value(json!({
            "id":"failed", "title":"implement", "role":"worker", "projectPath":"/repo", "cliTool":"codex",
            "status":"failed", "progress":0, "sortOrder":0, "createdAt":"now", "updatedAt":"now",
            "prompt":"original task", "metadata":{"dispatchEnvelope":{
                "version":1,"taskId":"old-task","bindingId":"failed","mode":"prompt","resolvedCliTool":"codex",
                "projectPath":"/repo","workspaceName":"workspace","profileId":"profile","runtimeKind":"wsl",
                "cwd":"/repo/subdir","permissionMode":"default","modelId":"chosen-model",
                "providerId":"provider","providerAccountId":"work","providerSelection":"explicit",
                "parentBindingId":"leader","parentSessionId":"old-parent-pty",
                "mcp":{"supported":true,"canControlOrchestration":true,"canReportResult":true}
            }}
        })).unwrap()
    }

    #[test]
    fn retry_requires_ready_service_and_stops_accepting_requests_on_shutdown() {
        let mut status = OrchestratorStatus::default();
        assert!(ready_port(&status, true).is_err());
        status.lifecycle = OrchestratorLifecycle::Ready;
        status.port = Some(12345);
        assert_eq!(ready_port(&status, true).unwrap(), 12345);
        assert!(ready_port(&status, false).is_err());
    }

    #[tokio::test]
    async fn retry_is_drained_by_http_shutdown_instead_of_detaching_a_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(Some(dir.path().to_string_lossy().into_owned()));
        let service = Arc::new(OrchestratorService::new(&paths));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        {
            let mut status = service.status.lock().unwrap();
            status.lifecycle = OrchestratorLifecycle::Ready;
            status.port = Some(port);
        }
        let (cancel, mut cancelled) = tokio::sync::watch::channel(false);
        *service.cancel_tx.lock().unwrap() = Some(cancel);
        let entered = Arc::new(tokio::sync::Notify::new());
        let complete = Arc::new(tokio::sync::Notify::new());
        let expected_token = service.token();
        let entered_request = entered.clone();
        let complete_request = complete.clone();
        let app = Router::new().route(
            RETRY_PATH,
            post(
                move |headers: HeaderMap, Json(request): Json<RetryRequest>| {
                    let entered = entered_request.clone();
                    let complete = complete_request.clone();
                    let token = expected_token.clone();
                    async move {
                        assert!(verify_token(&headers, &token));
                        assert_eq!(request.binding_id, "failed");
                        entered.notify_one();
                        complete.notified().await;
                        Json(failed_binding())
                    }
                },
            ),
        );
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = cancelled.changed().await;
                })
                .await
                .unwrap();
        });
        let caller = service.clone();
        let request = tokio::spawn(async move { caller.retry_dispatched_task("failed").await });
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        service.shutdown();
        assert!(service.retry_dispatched_task("failed").await.is_err());
        assert!(!request.is_finished());
        assert!(!server.is_finished());
        complete.notify_one();
        assert_eq!(request.await.unwrap().unwrap().id, "failed");
        tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
    }
}
