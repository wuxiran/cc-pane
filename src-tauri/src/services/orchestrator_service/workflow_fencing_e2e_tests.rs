//! S4 在途启动 fencing 的端到端复现（docs/123 §5.6），走真实的 `run_durable_dispatch`
//! 与 core 启动管线：同一个内存库上两个宿主（两个 `WorkflowService` + 两个 `LeaseService`，
//! 共享 TaskBinding 与终端后端，等同同一个 data.db 和同一个终端 daemon）。
//!
//! 交错全部用钩子强制：测试后端在 create_session 里把 A 停住并发「已进入」，测试在此期间
//! 让 B 接管、跑恢复，再放行。所有等待都有上限，没有 sleep。
use super::*;
use cc_panes_core::models::orchestration_lease::{
    AcquireOutcome, LeaseOwner, LeaseOwnerKind, ORCHESTRATOR_PROTOCOL,
};
use cc_panes_core::repository::{LeaseRepository, WorkflowRepository};
use cc_panes_core::services::session_launch::{
    clean_fenced_launch_epoch, LAUNCH_FENCED_UNCLEAN_MARKER,
};
use cc_panes_core::services::{LeaseService, LeaseStartup, RecoveryMode, WorkflowLease};
use chrono::{DateTime, Utc};
use std::sync::mpsc;

const BOUND: Duration = Duration::from_secs(10);

fn lease_host(
    db: &Arc<cc_panes_core::repository::Database>,
    id: &str,
    at: DateTime<Utc>,
) -> Arc<LeaseService> {
    Arc::new(LeaseService::with_clock(
        LeaseRepository::new(db.clone()),
        LeaseOwner {
            id: id.to_string(),
            kind: LeaseOwnerKind::Desktop,
            pid: 1,
            started_at: 0,
            protocol: ORCHESTRATOR_PROTOCOL,
        },
        Arc::new(move || at),
    ))
}

struct Race {
    d: DriverApp,
    host_b: Arc<WorkflowService>,
    lease_b: Arc<LeaseService>,
    wf: String,
}

/// A（`d.service`，桌面 AppState 里的那个）持有 epoch 1；B 时钟晚 31 秒，随时可接管。
async fn race(enforce: bool) -> Race {
    let d = driver_app();
    let t0 = Utc::now();
    let lease_a = lease_host(&d.workflow_db, "host-a", t0);
    let lease_b = lease_host(&d.workflow_db, "host-b", t0 + chrono::Duration::seconds(31));
    assert!(matches!(
        lease_a.acquire().expect("A"),
        AcquireOutcome::Acquired(_)
    ));
    d.service.set_lease(Some(WorkflowLease {
        service: lease_a,
        enforce,
        startup: LeaseStartup::SingleInstance,
    }));
    let host_b = Arc::new(WorkflowService::new(Arc::new(WorkflowRepository::new(
        d.workflow_db.clone(),
    ))));
    host_b.set_lease(Some(WorkflowLease {
        service: lease_b.clone(),
        enforce,
        startup: LeaseStartup::SingleInstance,
    }));
    let wf = d.create(json!({ "stages": single_task("x") })).await;
    Race {
        d,
        host_b,
        lease_b,
        wf,
    }
}

impl Race {
    /// 让 A 的下一次建会话停在后端里；返回「已进入」接收端与放行发送端。
    fn park_next_create(&self) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        *self.d.backend.on_next_create.lock().unwrap() = Some(Box::new(move || {
            let _ = entered_tx.send(());
            // 有上限：测试出错时 A 也会在 10 秒后自己走完。
            let _ = release_rx.recv_timeout(BOUND);
        }));
        (entered_rx, release_tx)
    }

    fn b_takes_over(&self) {
        match self.lease_b.acquire().expect("B") {
            AcquireOutcome::Acquired(grant) => {
                assert!(grant.took_over_expired);
                assert_eq!(grant.fence.epoch, 2);
            }
            other => panic!("B could not take over: {other:?}"),
        }
    }

    fn b_recovers(&self) -> Vec<String> {
        self.host_b
            .recover_claims(&self.d.app.state.task_binding_service, RecoveryMode::Shared)
            .expect("B recovery")
            .settled
    }

    fn kills(&self) -> Vec<String> {
        self.d.backend.kills.lock().unwrap().clone()
    }

    /// 子任务里拿到会话且没有失败的——也就是「成功的启动」。
    fn live_launches(&self) -> Vec<TaskBinding> {
        self.d
            .children(&self.wf)
            .into_iter()
            .filter(|child| child.session_id.is_some() && child.status != TaskBindingStatus::Failed)
            .collect()
    }
}

async fn entered(rx: mpsc::Receiver<()>) {
    tokio::task::spawn_blocking(move || rx.recv_timeout(BOUND))
        .await
        .expect("join")
        .expect("A never reached create_session");
}

/// docs/123 §5.6 第 4 条：旧宿主挂在建会话上时被接管 → 新宿主等待 → 旧宿主后检失败并
/// 补偿（kill、绑定 failed: fenced、不写 running、结算被 fence 挡掉）→ 新宿主放回 pending
/// 并重派。全程只有一次成功的启动。
#[tokio::test]
async fn a_host_taken_over_mid_create_compensates_and_the_new_host_redispatches_once() {
    let r = race(true).await;
    let (entered_rx, release) = r.park_next_create();
    let driver_a = desktop_workflow_driver(&r.d.app.state, r.d.service.clone());
    let wf = r.wf.clone();
    let a = tokio::spawn(async move { advance_one(&driver_a, &wf).await });
    entered(entered_rx).await;

    // A 在建会话里：回执已写（epoch 1），子绑定还没有会话。
    let child_a = r.d.children(&r.wf).pop().expect("A's child binding");
    assert_eq!(child_a.session_id, None);
    assert_eq!(r.d.task(&r.wf, 0, "x").status, WorkflowTaskStatus::Claimed);

    // B 接管并恢复：回执无会话、epoch 不同、在窗口内 → 等待，不判失败。
    r.b_takes_over();
    assert!(r.b_recovers().is_empty());
    assert_eq!(r.d.task(&r.wf, 0, "x").status, WorkflowTaskStatus::Claimed);

    // 放行 A：后检失败，关掉会话，绑定 failed: fenced，任务仍 claimed（A 的结算被挡）。
    release.send(()).expect("release A");
    tokio::time::timeout(BOUND, a)
        .await
        .expect("A finished")
        .expect("A join");
    assert_eq!(r.d.creates(), 1);
    assert_eq!(r.kills(), ["launch-session-1"]);
    let child_a = r.d.binding(&child_a.id);
    assert_eq!(child_a.status, TaskBindingStatus::Failed);
    assert_eq!(child_a.session_id, None, "running must never be written");
    assert_eq!(
        child_a
            .completion_summary
            .as_deref()
            .and_then(clean_fenced_launch_epoch),
        Some(1)
    );
    assert_eq!(r.d.task(&r.wf, 0, "x").status, WorkflowTaskStatus::Claimed);
    assert!(r.live_launches().is_empty());
    assert!(
        r.d.backend.alive().is_empty(),
        "no backend process survives"
    );

    // B 再恢复：见到 fenced 回执 → 放回 pending；B 推进并重派。
    assert_eq!(r.b_recovers(), [r.wf.clone()]);
    assert_eq!(r.d.task(&r.wf, 0, "x").status, WorkflowTaskStatus::Pending);
    advance_one(
        &desktop_workflow_driver(&r.d.app.state, r.host_b.clone()),
        &r.wf,
    )
    .await;
    assert_eq!(r.d.creates(), 2);
    assert_eq!(r.kills(), ["launch-session-1"]);
    let second = r.d.running_child(&r.wf, 0, "x");
    assert_ne!(second, child_a.id);
    let live = r.live_launches();
    assert_eq!(live.len(), 1, "exactly one successful launch: {live:?}");
    assert_eq!(live[0].id, second);
    assert_eq!(live[0].session_id.as_deref(), Some("launch-session-2"));
    assert_eq!(
        r.d.backend.alive(),
        ["launch-session-2"],
        "one worker process"
    );
}

/// Review MUST-FIX 2: the kill did not stop A's worker. The compensation is
/// unclean, so B never re-dispatches; it fails the claim after the window and
/// exactly one worker process (A's) exists throughout.
#[tokio::test]
async fn an_unconfirmed_kill_is_never_redispatched() {
    let r = race(true).await;
    r.d.backend
        .kill_does_not_stop
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (entered_rx, release) = r.park_next_create();
    let driver_a = desktop_workflow_driver(&r.d.app.state, r.d.service.clone());
    let wf = r.wf.clone();
    let a = tokio::spawn(async move { advance_one(&driver_a, &wf).await });
    entered(entered_rx).await;
    r.b_takes_over();
    release.send(()).expect("release A");
    tokio::time::timeout(BOUND, a)
        .await
        .expect("A finished")
        .expect("A join");
    let child_a = r.d.children(&r.wf).pop().expect("A's child");
    let summary =
        r.d.binding(&child_a.id)
            .completion_summary
            .unwrap_or_default();
    assert!(summary.contains(LAUNCH_FENCED_UNCLEAN_MARKER), "{summary}");
    assert_eq!(r.d.backend.alive(), ["launch-session-1"]);

    let bindings = &r.d.app.state.task_binding_service;
    let now = Utc::now();
    assert!(r
        .host_b
        .recover_claims_at(bindings, now, RecoveryMode::Shared)
        .expect("recover")
        .settled
        .is_empty());
    let after = now + cc_panes_core::services::in_flight_launch_window();
    r.host_b
        .recover_claims_at(bindings, after, RecoveryMode::Shared)
        .expect("recover");
    assert_eq!(r.d.task(&r.wf, 0, "x").status, WorkflowTaskStatus::Failed);
    assert_eq!(r.d.creates(), 1, "never re-dispatched");
    assert_eq!(r.d.backend.alive(), ["launch-session-1"]);
}

/// 新宿主等不到旧宿主（旧宿主在建会话中途死掉、没有补偿）：窗口过后按旧规则判失败，
/// 不重派——宁可失败也不冒重复启动的险。
#[tokio::test]
async fn without_compensation_the_new_host_fails_the_claim_after_the_window() {
    let r = race(true).await;
    let (entered_rx, release) = r.park_next_create();
    let driver_a = desktop_workflow_driver(&r.d.app.state, r.d.service.clone());
    let wf = r.wf.clone();
    let a = tokio::spawn(async move { advance_one(&driver_a, &wf).await });
    entered(entered_rx).await;
    r.b_takes_over();
    // 「A 死了」：它的任务被丢掉，后检永远不会跑。
    a.abort();
    let started = Utc::now();
    let bindings = &r.d.app.state.task_binding_service;
    let report = r
        .host_b
        .recover_claims_at(bindings, started, RecoveryMode::Shared)
        .expect("recover");
    assert!(report.settled.is_empty());
    let after = started + cc_panes_core::services::in_flight_launch_window();
    let report = r
        .host_b
        .recover_claims_at(bindings, after, RecoveryMode::Shared)
        .expect("recover");
    assert_eq!(report.settled, [r.wf.clone()]);
    assert_eq!(r.d.task(&r.wf, 0, "x").status, WorkflowTaskStatus::Failed);
    drop(release);
}

/// `leaseEnforce` 关（桌面默认）：同样的接管只记日志，启动照常完成——会话保留、子绑定
/// running、任务 running，不 kill。与今天的桌面一致。
#[tokio::test]
async fn enforce_off_launch_is_unchanged_by_a_takeover() {
    let r = race(false).await;
    let (entered_rx, release) = r.park_next_create();
    let driver_a = desktop_workflow_driver(&r.d.app.state, r.d.service.clone());
    let wf = r.wf.clone();
    let a = tokio::spawn(async move { advance_one(&driver_a, &wf).await });
    entered(entered_rx).await;
    r.b_takes_over();
    release.send(()).expect("release A");
    tokio::time::timeout(BOUND, a)
        .await
        .expect("A finished")
        .expect("A join");
    assert!(r.kills().is_empty());
    let child = r.d.running_child(&r.wf, 0, "x");
    assert_eq!(
        r.d.binding(&child).session_id.as_deref(),
        Some("launch-session-1")
    );
    assert_eq!(r.live_launches().len(), 1);
}

/// Review round 2, MUST-FIX 2: the real lost-CAS path records recovery ownership
/// on a stamped child (so a manual retry is refused, whatever order the other
/// host's release runs in), and leaves an unstamped child exactly as on dev.
#[tokio::test]
async fn a_lost_receipt_cas_hands_a_stamped_child_to_recovery_only() {
    let d = driver_app();
    let bindings = &d.app.state.task_binding_service;
    let handler = McpToolHandler::new(d.app.state.clone());
    let child = |metadata: Value| {
        bindings
            .create(
                serde_json::from_value(json!({
                    "title": "child", "projectPath": d.project, "metadata": metadata,
                }))
                .expect("request"),
            )
            .expect("create")
    };
    let stamped_meta = json!({"workflowTask": {
        "workflowId": "wf", "stageIndex": 0, "taskKey": "x", "claimGeneration": 1, "leaseEpoch": 1
    }});
    let stamped = child(stamped_meta.clone());
    handler.mark_workflow_child_failed(
        &stamped.id,
        "workflow claim lost before launch",
        Some(&stamped_meta),
        true,
    );
    let stamped = bindings.get(&stamped.id).unwrap().unwrap();
    assert_eq!(stamped.status, TaskBindingStatus::Failed);
    assert!(cc_panes_core::services::is_workflow_recovery_owned(
        &stamped
    ));
    assert_eq!(
        stamped.metadata.as_ref().unwrap()["workflowTask"]["recovery"]["reason"],
        json!("receiptNotCommitted")
    );

    let plain_meta = json!({"workflowTask": {
        "workflowId": "wf", "stageIndex": 0, "taskKey": "x", "claimGeneration": 1
    }});
    let plain = child(plain_meta.clone());
    handler.mark_workflow_child_failed(
        &plain.id,
        "workflow claim lost before launch",
        Some(&plain_meta),
        true,
    );
    let plain = bindings.get(&plain.id).unwrap().unwrap();
    assert_eq!(plain.status, TaskBindingStatus::Failed);
    assert_eq!(
        plain.metadata,
        Some(plain_meta),
        "unstamped: metadata untouched"
    );
    assert!(!cc_panes_core::services::is_workflow_recovery_owned(&plain));
}

/// Review round 3, item 2: a receipt *storage* error is not a lost CAS. The
/// dispatcher fails the stamped child the ordinary way (no recovery ownership),
/// so it stays manually retryable once the workflow settles the claim it owns.
#[tokio::test]
async fn a_receipt_storage_error_is_an_ordinary_failure() {
    let mut d = driver_app();
    // The workflow service is unavailable: binding the receipt is a storage error.
    d.app.state.late_services.workflow = ports::Late::new(|| None);
    let mut launch: McpLaunchTaskParams = serde_json::from_value(json!({
        "projectPath": d.project, "prompt": "do x", "title": "storage", "placement": "tab",
    }))
    .expect("params");
    launch.binding_metadata = Some(json!({"workflowTask": {
        "workflowId": "wf-storage", "stageIndex": 0, "taskKey": "x",
        "claimGeneration": 1, "leaseEpoch": 1
    }}));
    let response = McpToolHandler::new(d.app.state.clone())
        .run_durable_dispatch(launch, Extensions::default())
        .await;
    assert!(response.starts_with("错误"), "{response}");
    assert!(!response.contains("workflow claim lost"), "{response}");
    let child = d
        .app
        .state
        .task_binding_service
        .find_workflow_receipts("workflowTask", "wf-storage", 0, "x", 1)
        .expect("lookup")
        .pop()
        .expect("the child binding");
    assert_eq!(child.status, TaskBindingStatus::Failed);
    assert!(child.metadata.as_ref().unwrap()["workflowTask"]
        .get("recovery")
        .is_none());
    assert!(!cc_panes_core::services::is_workflow_recovery_owned(&child));
    assert_eq!(d.creates(), 0, "never launched");
}

/// Review round 4: a stamped child that failed ordinarily (storage error) is not
/// retryable by hand while its own claim is still outstanding without a receipt,
/// and becomes retryable as soon as that claim is settled.
#[tokio::test]
async fn manual_retry_waits_until_the_childs_claim_is_settled() {
    let r = race(true).await;
    let mut job =
        r.d.service
            .advance(&r.wf, &r.d.app.state.task_binding_service)
            .unwrap()
            .unwrap()
            .jobs
            .remove(0);
    assert!(r.d.service.renew_claim(&mut job).unwrap());
    let metadata = r.d.service.receipt_metadata(&job);
    assert!(metadata.pointer("/workflowTask/leaseEpoch").is_some());
    let child: TaskBinding = serde_json::from_value(json!({
        "id": "child", "title": "x", "role": "worker", "projectPath": r.d.project, "cliTool": "codex",
        "status": "failed", "progress": 0, "sortOrder": 0, "createdAt": "now",
        "updatedAt": "now", "completionSummary": "错误: database is locked",
        "metadata": metadata,
    }))
    .unwrap();

    let refused = crate::services::orchestrator_service::dispatch_retry::refuse_while_workflow_claim_outstanding(
        &r.d.app.state,
        &child,
    )
    .expect_err("claim still outstanding");
    assert!(refused.contains("still unsettled"), "{refused}");

    // The workflow settles its claim (dispatch failed): the retry is allowed.
    r.d.service
        .dispatch_failed(&job, "database is locked")
        .unwrap();
    crate::services::orchestrator_service::dispatch_retry::refuse_while_workflow_claim_outstanding(
        &r.d.app.state,
        &child,
    )
    .expect("settled claim: ordinary retry");

    // Unstamped children never consult the workflow (enforcement off: dev).
    let mut plain = child.clone();
    plain.metadata.as_mut().unwrap()["workflowTask"]
        .as_object_mut()
        .unwrap()
        .remove("leaseEpoch");
    crate::services::orchestrator_service::dispatch_retry::refuse_while_workflow_claim_outstanding(
        &r.d.app.state,
        &plain,
    )
    .expect("unstamped");
}
