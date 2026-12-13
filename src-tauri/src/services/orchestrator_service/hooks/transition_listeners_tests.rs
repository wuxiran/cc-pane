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
    let fallback = heavy_job_gate_or_passthrough(&app.state);
    let again = heavy_job_gate_or_passthrough(&app.state);
    assert!(!Arc::ptr_eq(&fallback, &again), "替身每次现建，不缓存");

    let managed = Arc::new(crate::services::HeavyJobGateState::new(
        app.state.token.clone(),
        Arc::new(crate::services::heavy_job_routes::DisabledHeavyJobEnvironment),
    ));
    let mut late = empty_late_services();
    let for_late = managed.clone();
    late.heavy_job_gate = ports::Late::new(move || Some(for_late.clone()));
    let app =
        AppState::for_test_with_late_services(Arc::new(DirectiveTestBackend::default()), late);
    assert!(Arc::ptr_eq(
        &heavy_job_gate_or_passthrough(&app.state),
        &managed
    ));
}
