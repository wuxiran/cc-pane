//! 1.15 前置：`start()` 的两个状态机 listener（`install_transition_listeners`）与 heavy job
//! 门禁回退。真实 `SessionStateMachine` 喂 hook 事件；派发经注入的 spawner 记录，不真正跑补投。
use super::test_support::*;
use super::*;

const LEADER: &str = "leader-session";

/// spawner 每次被调用时记下「此刻 leader 已有几次 hook 状态回写」，任务本身丢弃。
#[derive(Default)]
struct SpawnProbe {
    hook_writes_at_spawn: Mutex<Vec<usize>>,
}

fn installed(backend: &Arc<DirectiveTestBackend>) -> (TestApp, Arc<SpawnProbe>) {
    let app = AppState::for_test(backend.clone());
    let probe = Arc::new(SpawnProbe::default());
    let probe_for_spawn = probe.clone();
    let backend_for_spawn = backend.clone();
    install_transition_listeners(
        &app.state,
        app.turn_notify.clone(),
        Arc::new(move |_task| {
            let writes = backend_for_spawn
                .hook_status_writes
                .lock()
                .unwrap()
                .iter()
                .filter(|write| write.session_id == LEADER)
                .count();
            probe_for_spawn
                .hook_writes_at_spawn
                .lock()
                .unwrap()
                .push(writes);
        }),
    );
    (app, probe)
}

fn queue_report(app: &TestApp, worker_id: &str) {
    let mut map = app.state.pending_worker_reports.lock().unwrap();
    enqueue_pending_report_at_attempt(
        &mut map,
        LEADER,
        test_pending_report_worker(worker_id),
        0,
        std::time::Instant::now(),
    );
}

fn pending_len(app: &TestApp) -> usize {
    app.state
        .pending_worker_reports
        .lock()
        .unwrap()
        .get(LEADER)
        .map_or(0, |queue| queue.len())
}

fn hook(app: &TestApp, event: &str) {
    let event = cc_panes_core::services::session_state_machine::parse_cc_pane_event_name(event)
        .expect("known event");
    app.state
        .session_state_machine
        .on_event(LEADER, &event, None, &serde_json::json!({}));
}

/// 注册顺序：leader 回到 Idle 时，通知 listener 先把状态回写到终端后端，补投 listener
/// 之后才派补投任务（补投会重读 get_all_status，依赖这次回写）。
#[tokio::test]
async fn status_write_back_runs_before_report_flush_is_spawned() {
    let backend = Arc::new(DirectiveTestBackend::default());
    let (app, probe) = installed(&backend);
    hook(&app, "prompt-before");
    queue_report(&app, "w1");

    hook(&app, "turn-end");

    let spawned = probe.hook_writes_at_spawn.lock().unwrap().clone();
    assert_eq!(spawned.len(), 1, "有排队 report 的 Idle 跃迁只派一次补投");
    let writes = backend
        .hook_status_writes
        .lock()
        .unwrap()
        .iter()
        .filter(|write| write.session_id == LEADER)
        .map(|write| write.status)
        .collect::<Vec<_>>();
    assert_eq!(writes.last(), Some(&SessionStatus::Idle));
    assert_eq!(
        spawned[0],
        writes.len(),
        "派补投时 Idle 回写必须已经发生（通知 listener 先注册）"
    );
    assert_eq!(
        pending_len(&app),
        1,
        "队列由补投任务取走，listener 本身不动"
    );
}

/// Idle 但没有排队的 report：不派任务；非 Idle 的活跃状态（Thinking）也不派。
#[tokio::test]
async fn flush_listener_spawns_only_for_idle_with_pending_reports() {
    let backend = Arc::new(DirectiveTestBackend::default());
    let (app, probe) = installed(&backend);
    hook(&app, "prompt-before");
    hook(&app, "turn-end");
    assert!(probe.hook_writes_at_spawn.lock().unwrap().is_empty());

    queue_report(&app, "w1");
    hook(&app, "prompt-before");
    assert!(probe.hook_writes_at_spawn.lock().unwrap().is_empty());
    assert_eq!(pending_len(&app), 1);
}

/// leader 退出：队列清空、给每条丢弃的 report 推 pipe 事件，不派补投。
#[tokio::test]
async fn leader_exit_clears_pending_reports_and_emits() {
    let backend = Arc::new(DirectiveTestBackend::default());
    let (app, probe) = installed(&backend);
    hook(&app, "prompt-before");
    queue_report(&app, "w1");
    queue_report(&app, "w2");
    let events_before = app.pipe_events.lock().unwrap().len();

    hook(&app, "session-end");

    assert_eq!(pending_len(&app), 0);
    assert!(probe.hook_writes_at_spawn.lock().unwrap().is_empty());
    let events = app.pipe_events.lock().unwrap()[events_before..].to_vec();
    assert_eq!(events.len(), 2, "{events:?}");
    assert!(
        events
            .iter()
            .all(|event| event.to_string().contains("leader-exited")),
        "{events:?}"
    );
}

/// heavy job 门禁：lib.rs manage 了就用同一份；拿不到时挂透传替身（不 panic）。
#[test]
fn heavy_job_gate_prefers_managed_state_and_falls_back_to_passthrough() {
    let app = AppState::for_test(Arc::new(DirectiveTestBackend::default()));
    let missing = empty_desktop_late_services().heavy_job_gate;
    let fallback = heavy_job_gate_or_passthrough(&missing, &app.state.token);
    let again = heavy_job_gate_or_passthrough(&missing, &app.state.token);
    assert!(!Arc::ptr_eq(&fallback, &again), "替身每次现建，不缓存");

    let managed = Arc::new(crate::services::HeavyJobGateState::new(
        app.state.token.clone(),
        Arc::new(crate::services::heavy_job_routes::DisabledHeavyJobEnvironment),
    ));
    let for_late = managed.clone();
    let late = ports::Late::new(move || Some(for_late.clone()));
    assert!(Arc::ptr_eq(
        &heavy_job_gate_or_passthrough(&late, &app.state.token),
        &managed
    ));
}

/// 补投 future 真跑起来：leader 回到 Idle 后，排队的 worker report 投给该 worker 的 leader
/// 会话，队列清空，并推 delivered pipe 事件（SpawnProbe 丢弃 future，测不到这条接线）。
#[tokio::test]
async fn idle_leader_flush_delivers_queued_report_to_its_leader() {
    let backend = Arc::new(DirectiveTestBackend::default());
    let app = AppState::for_test(backend.clone());
    let service = &app.state.task_binding_service;
    let (leader, workers) = register_directive_plan(service, &["worker-session"]);
    let worker = service
        .update(
            &workers[0].id,
            UpdateTaskBindingRequest {
                status: Some(TaskBindingStatus::Completed),
                completion_summary: Some("flushed summary".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(worker.parent_id.as_deref(), Some(leader.id.as_str()));
    let handle = tokio::runtime::Handle::current();
    install_transition_listeners(
        &app.state,
        app.turn_notify.clone(),
        Arc::new(move |task| {
            handle.spawn(task);
        }),
    );
    hook(&app, "prompt-before");
    {
        let mut map = app.state.pending_worker_reports.lock().unwrap();
        enqueue_pending_report_at_attempt(
            &mut map,
            LEADER,
            worker.clone(),
            0,
            std::time::Instant::now(),
        );
    }

    // 后端看到的 leader 状态与 hook 一致（测试后端的 apply_hook_status 只记录不改状态）。
    backend.set_status(LEADER, SessionStatus::Idle);
    hook(&app, "turn-end");

    // 等 delivered 事件，而不是等 submits：submit 在 spawn_blocking 线程里记下，补投任务要
    // 再被调度一次才推 delivered。只等 submits 会在两者之间读事件（偶发 delivered 为空）。
    let delivered_events = || -> Vec<serde_json::Value> {
        app.pipe_events
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event["phase"] == "delivered")
            .cloned()
            .collect()
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while delivered_events().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "补投没有送达: submits={:?}",
            backend.submits()
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let submits = backend.submits();
    assert_eq!(submits.len(), 1, "{submits:?}");
    assert_eq!(submits[0].0, LEADER);
    assert!(submits[0].1.contains("flushed summary"), "{}", submits[0].1);
    assert_eq!(pending_len(&app), 0);
    let delivered = delivered_events();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0]["toSession"], LEADER);
    assert_eq!(delivered[0]["fromBinding"], worker.id.as_str());
    assert_eq!(delivered[0]["toBinding"], leader.id.as_str());
}

/// 回退的透传门禁经真实路由可用（acquire 直接 passthrough），且与 AppState 共用同一个令牌
/// 句柄：轮换后旧令牌立即 401、新令牌立即通过（不是构造时对 `current()` 的快照）。
#[tokio::test]
async fn heavy_job_fallback_router_passes_through_and_follows_token_rotation() {
    let app = AppState::for_test(Arc::new(DirectiveTestBackend::default()));
    let router = crate::services::heavy_job_routes::router(heavy_job_gate_or_passthrough(
        &empty_desktop_late_services().heavy_job_gate,
        &app.state.token,
    ));
    let acquire = |token: &'static str| {
        HttpCall::new("POST", "/acquire")
            .token(Some(token))
            .json(serde_json::json!({ "sessionId": "s1", "cmd": "cargo build", "wait": false }))
    };

    let granted = http(&router, acquire(TEST_TOKEN)).await;
    assert_eq!(granted.status, StatusCode::OK);
    assert_eq!(
        granted.json()["outcome"],
        "passthrough",
        "{:?}",
        granted.json()
    );

    app.state.token.replace("rotated-token".to_string());
    let stale = http(&router, acquire(TEST_TOKEN)).await;
    assert_eq!(stale.status, StatusCode::UNAUTHORIZED);
    let fresh = http(&router, acquire("rotated-token")).await;
    assert_eq!(fresh.status, StatusCode::OK);
    assert_eq!(fresh.json()["outcome"], "passthrough");
}
