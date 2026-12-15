//! Both hosts serve the same HTTP protocol. Desktop reaping uses the long-lived app runtime.
pub use cc_panes_core::services::{
    heavy_job_environment::AppHeavyJobEnvironment, heavy_job_runtime::DisabledHeavyJobEnvironment,
};
pub use cc_panes_orchestrator::heavy_jobs::{router, HeavyJobGateState};

pub fn spawn_reaper(gate: &HeavyJobGateState) {
    gate.start_reaper(|future| {
        tauri::async_runtime::spawn(future);
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use axum::{http::StatusCode, Router};
    use cc_panes_core::services::{
        heavy_job_gate::{GateConfig, Lease},
        heavy_job_runtime::HeavyJobEnvironment,
    };
    use parking_lot::Mutex;
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    use tower::ServiceExt;

    type ReleasedRecord = (String, Option<i32>, Option<u64>);
    type QueueEvent = (String, Option<(u32, u32)>);

    struct RecordingEnv {
        config: Mutex<GateConfig>,
        granted: Mutex<Vec<String>>,
        released: Mutex<Vec<ReleasedRecord>>,
        queue_events: Mutex<Vec<QueueEvent>>,
    }

    impl RecordingEnv {
        fn with(config: GateConfig) -> Arc<Self> {
            Arc::new(Self {
                config: Mutex::new(config),
                granted: Mutex::new(Vec::new()),
                released: Mutex::new(Vec::new()),
                queue_events: Mutex::new(Vec::new()),
            })
        }
    }

    impl HeavyJobEnvironment for RecordingEnv {
        fn gate_config(&self) -> GateConfig {
            *self.config.lock()
        }
        fn on_granted(&self, lease: &Lease) {
            self.granted.lock().push(lease.session_id.clone());
        }
        fn on_released(&self, lease: &Lease, exit_code: Option<i32>, duration_ms: Option<u64>) {
            self.released
                .lock()
                .push((lease.session_id.clone(), exit_code, duration_ms));
        }
        fn on_queue_changed(&self, session_id: &str, position: Option<(u32, u32)>) {
            self.queue_events
                .lock()
                .push((session_id.to_string(), position));
        }
    }

    const TOKEN: &str = "test-token";

    fn enabled(slots: u32) -> GateConfig {
        GateConfig {
            enabled: true,
            slots,
            timeout: Duration::from_secs(300),
        }
    }

    fn app(env: Arc<RecordingEnv>, long_poll: Duration) -> Router {
        router(Arc::new(HeavyJobGateState::with_long_poll(
            TOKEN.to_string(),
            env,
            long_poll,
        )))
    }

    async fn post(
        app: &Router,
        path: &str,
        token: Option<&str>,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let mut request = Request::builder()
            .method("POST")
            .uri(path)
            .header("content-type", "application/json");
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, json)
    }

    fn acquire(session: &str, wait: bool) -> serde_json::Value {
        serde_json::json!({ "sessionId": session, "cmd": "cargo build -p x", "wait": wait })
    }

    #[tokio::test]
    async fn rejects_missing_or_wrong_token() {
        let app = app(RecordingEnv::with(enabled(1)), Duration::from_millis(10));
        let (status, _) = post(&app, "/acquire", None, acquire("a", false)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = post(&app, "/acquire", Some("nope"), acquire("a", false)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = post(
            &app,
            "/release",
            None,
            serde_json::json!({ "leaseId": "x" }),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn rotated_orchestrator_token_is_enforced_immediately() {
        let token = crate::services::OrchestratorToken::new(TOKEN);
        let app = router(Arc::new(HeavyJobGateState::with_long_poll(
            token.clone(),
            RecordingEnv::with(GateConfig::disabled()),
            Duration::from_millis(10),
        )));
        let (status, _) = post(&app, "/acquire", Some(TOKEN), acquire("a", false)).await;
        assert_eq!(status, StatusCode::OK);
        token.replace("rotated".to_string());
        let (status, _) = post(&app, "/acquire", Some(TOKEN), acquire("a", false)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = post(&app, "/acquire", Some("rotated"), acquire("a", false)).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn disabled_gate_returns_passthrough_and_never_grants() {
        let env = RecordingEnv::with(GateConfig::disabled());
        let app = app(env.clone(), Duration::from_millis(10));
        let (status, json) = post(&app, "/acquire", Some(TOKEN), acquire("a", true)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["outcome"], "passthrough");
        assert_eq!(json["reason"], "gate disabled");
        assert!(env.granted.lock().is_empty());
    }

    #[tokio::test]
    async fn grants_then_long_poll_returns_queued_after_deadline_and_emits_position() {
        let env = RecordingEnv::with(enabled(1));
        let app = app(env.clone(), Duration::from_millis(60));

        let (_, first) = post(&app, "/acquire", Some(TOKEN), acquire("a", false)).await;
        assert_eq!(first["outcome"], "granted");
        assert_eq!(first["target"], "local");
        assert_eq!(first["forced"], false);
        assert_eq!(env.granted.lock().as_slice(), ["a".to_string()]);

        let started = Instant::now();
        let (_, second) = post(&app, "/acquire", Some(TOKEN), acquire("b", true)).await;
        assert!(
            started.elapsed() >= Duration::from_millis(60),
            "must long-poll"
        );
        assert_eq!(second["outcome"], "queued");
        assert_eq!(second["position"], 1);
        assert_eq!(second["total"], 1);
        assert_eq!(
            env.queue_events.lock().as_slice(),
            [("b".to_string(), Some((1, 1)))]
        );
    }

    /// 审查 #7：排队中的会话每次再来轮询都把位次再发一遍（前端 chip 的 TTL 续命），
    /// 首次入队不重复发。
    #[tokio::test]
    async fn re_polling_while_queued_refreshes_the_queue_event() {
        let env = RecordingEnv::with(enabled(1));
        let app = app(env.clone(), Duration::from_millis(10));
        post(&app, "/acquire", Some(TOKEN), acquire("a", false)).await;
        let (_, first) = post(&app, "/acquire", Some(TOKEN), acquire("b", false)).await;
        assert_eq!(first["outcome"], "queued");
        assert_eq!(
            env.queue_events.lock().as_slice(),
            [("b".to_string(), Some((1, 1)))],
            "first enqueue emits exactly once"
        );
        let (_, again) = post(&app, "/acquire", Some(TOKEN), acquire("b", false)).await;
        assert_eq!(again["outcome"], "queued");
        assert_eq!(
            env.queue_events.lock().as_slice(),
            [
                ("b".to_string(), Some((1, 1))),
                ("b".to_string(), Some((1, 1)))
            ],
            "re-poll refreshes the same position"
        );
        // 不排队的会话来轮询：没有可刷新的
        post(&app, "/acquire", Some(TOKEN), acquire("a", false)).await;
        assert_eq!(env.queue_events.lock().len(), 2);
    }

    #[tokio::test]
    async fn release_hands_over_slot_clears_queue_event_and_records_exit() {
        let env = RecordingEnv::with(enabled(1));
        let app = app(env.clone(), Duration::from_millis(10));
        let (_, first) = post(&app, "/acquire", Some(TOKEN), acquire("a", false)).await;
        let lease_id = first["leaseId"].as_str().unwrap().to_string();
        post(&app, "/acquire", Some(TOKEN), acquire("b", false)).await;

        let (_, hb) = post(
            &app,
            "/heartbeat",
            Some(TOKEN),
            serde_json::json!({ "leaseId": lease_id }),
        )
        .await;
        assert_eq!(hb["alive"], true);

        let (_, released) = post(
            &app,
            "/release",
            Some(TOKEN),
            serde_json::json!({ "leaseId": lease_id, "exitCode": 7, "durationMs": 1234 }),
        )
        .await;
        assert_eq!(released["released"], true);
        assert_eq!(
            env.released.lock().as_slice(),
            [("a".to_string(), Some(7), Some(1234))]
        );
        // b 不再排队（挂起授予）→ 事件 None
        assert_eq!(
            env.queue_events.lock().last(),
            Some(&("b".to_string(), None))
        );
        let (_, second) = post(&app, "/acquire", Some(TOKEN), acquire("b", false)).await;
        assert_eq!(second["outcome"], "granted");

        // 幂等 / 未知
        let (_, again) = post(
            &app,
            "/release",
            Some(TOKEN),
            serde_json::json!({ "leaseId": lease_id }),
        )
        .await;
        assert_eq!(again["released"], false);
        let (_, hb) = post(
            &app,
            "/heartbeat",
            Some(TOKEN),
            serde_json::json!({ "leaseId": "ghost" }),
        )
        .await;
        assert_eq!(hb["alive"], false);
    }

    #[tokio::test]
    async fn list_returns_snapshot_and_label_overrides_normalized_cmd() {
        let env = RecordingEnv::with(enabled(1));
        let app = app(env.clone(), Duration::from_millis(10));
        post(
            &app,
            "/acquire",
            Some(TOKEN),
            serde_json::json!({ "sessionId": "a", "cmd": "cd x && cargo test -p y", "label": "full test" }),
        )
        .await;
        post(&app, "/acquire", Some(TOKEN), acquire("b", false)).await;

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header("authorization", format!("Bearer {TOKEN}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["enabled"], true);
        assert_eq!(json["held"][0]["cmdNormalized"], "full test");
        assert_eq!(json["held"][0]["target"], "local");
        assert_eq!(json["queue"][0]["sessionId"], "b");
        assert_eq!(json["queue"][0]["position"], 1);
    }

    #[tokio::test]
    async fn toggling_setting_live_is_honoured_on_next_acquire() {
        let env = RecordingEnv::with(GateConfig::disabled());
        let app = app(env.clone(), Duration::from_millis(10));
        let (_, json) = post(&app, "/acquire", Some(TOKEN), acquire("a", false)).await;
        assert_eq!(json["outcome"], "passthrough");
        *env.config.lock() = enabled(1);
        let (_, json) = post(&app, "/acquire", Some(TOKEN), acquire("a", false)).await;
        assert_eq!(json["outcome"], "granted");
    }
    #[test]
    fn overlapping_lease_effects_restore_only_after_last_release() {
        let escalations = GateEscalations::default();
        escalations.begin("s", "old");
        escalations.begin("s", "new");
        assert!(!escalations.finish("s", "old"));
        assert!(escalations.finish("s", "new"));
        assert!(escalations.active.lock().is_empty());
    }
}
