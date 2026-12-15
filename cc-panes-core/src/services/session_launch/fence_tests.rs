//! S4 在途启动 fencing（docs/123 §5.6）在启动管线里的契约：job 捕获的租约 fence 在
//! 建会话前后各查一次；后检失败时关掉刚建的会话，不挂派发绑定、不记账、不通告。
//! `leaseEnforce` 关时只记日志，管线与今天一模一样。
//!
//! 两个宿主 = 同一个内存库上的两个 `LeaseService`（不同 owner、各自的时钟）。接管靠时钟：
//! B 的时钟比 A 最后一次心跳晚 31 秒（TTL 30 秒），申请即为过期接管，epoch +1。
use super::*;
use crate::models::orchestration_lease::{
    AcquireOutcome, LeaseOwner, LeaseOwnerKind, ORCHESTRATOR_PROTOCOL,
};
use crate::repository::LeaseRepository;
use crate::services::LeaseService;
use chrono::{DateTime, Utc};

fn host(db: &Arc<Database>, id: &str, at: DateTime<Utc>) -> Arc<LeaseService> {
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

/// 宿主 A 持有租约（epoch 1），以及一个时钟晚 31 秒、随时可以接管的宿主 B。
struct Hosts {
    db: Arc<Database>,
    a: Arc<LeaseService>,
    b: Arc<LeaseService>,
}

impl Hosts {
    fn new() -> Self {
        let db = Arc::new(Database::new_fallback().expect("lease db"));
        let t0 = Utc::now();
        let a = host(&db, "host-a", t0);
        let b = host(&db, "host-b", t0 + chrono::Duration::seconds(31));
        assert!(matches!(
            a.acquire().expect("A acquires"),
            AcquireOutcome::Acquired(_)
        ));
        Self { db, a, b }
    }

    fn fence_of_a(&self, enforce: bool) -> LaunchFence {
        LaunchFence::new(self.a.clone(), self.a.fence().expect("A holds"), enforce)
    }

    fn take_over(b: &LeaseService) {
        match b.acquire().expect("B acquires") {
            AcquireOutcome::Acquired(grant) => assert!(grant.took_over_expired),
            other => panic!("B could not take over: {other:?}"),
        }
    }
}

fn dispatch_binding(fx: &Fixture) -> TaskBinding {
    fx.ctx
        .task_binding_service
        .create(
            serde_json::from_value::<CreateTaskBindingRequest>(serde_json::json!({
                "title": "workflow child",
                "projectPath": fx.project,
            }))
            .expect("binding request"),
        )
        .expect("create binding")
}

fn fenced_spec(fx: &Fixture, binding: &TaskBinding, fence: LaunchFence) -> LaunchSpec {
    let mut spec = spec(LaunchSurface::Mcp, &fx.project, "hello");
    spec.dispatch_binding_id = Some(binding.id.clone());
    spec.dispatch_task_id = Some("dispatch-1".to_string());
    spec.launch_fence = Some(fence);
    spec
}

fn binding_now(fx: &Fixture, id: &str) -> TaskBinding {
    fx.ctx
        .task_binding_service
        .get(id)
        .expect("get")
        .expect("binding")
}

/// 租约在手：前检、建会话、后检，然后照常挂绑定、记日志、通告。
#[tokio::test]
async fn a_held_fence_is_checked_around_create_and_launches_normally() {
    let fx = fixture();
    let hosts = Hosts::new();
    let binding = dispatch_binding(&fx);
    let env = in_process_env();
    let outcome = launch(
        &fx,
        &env,
        fenced_spec(&fx, &binding, hosts.fence_of_a(true)),
    )
    .await
    .expect("launch");
    assert_eq!(
        env.steps(),
        [
            "step:resolve_context",
            "step:replay_account",
            "step:fence_before_create",
            "create",
            "step:fence_after_create",
            "step:attach_dispatch_binding",
            "step:log_session_created",
            "announce",
        ]
    );
    assert!(env.fake_backend().kills.lock().unwrap().is_empty());
    assert_eq!(
        binding_now(&fx, &binding.id).session_id,
        Some(outcome.session_id)
    );
}

/// 前检失败（租约在派发之后、建会话之前易主）：不建会话，什么都不记，错误带标记。
#[tokio::test]
async fn a_lost_fence_before_create_creates_no_session() {
    let fx = fixture();
    let hosts = Hosts::new();
    let fence = hosts.fence_of_a(true);
    Hosts::take_over(&hosts.b);
    let binding = dispatch_binding(&fx);
    let env = in_process_env();

    let error = launch(&fx, &env, fenced_spec(&fx, &binding, fence))
        .await
        .expect_err("fenced");
    assert!(matches!(
        &error,
        LaunchError::Fenced {
            stage: FenceStage::BeforeCreate,
            session_id: None,
            kill_error: None,
            ..
        }
    ));
    assert!(env.creates().is_empty(), "no session may be created");
    assert_eq!(
        env.steps(),
        [
            "step:resolve_context",
            "step:replay_account",
            "step:fence_before_create",
        ]
    );
    assert!(error.mcp_message().contains(LAUNCH_FENCED_MARKER));
    assert!(fx.ctx.tasks.lock().unwrap().is_empty());
    assert_eq!(binding_now(&fx, &binding.id).session_id, None);
}

/// 后检失败（建会话期间被接管）：关掉刚建的会话；不挂派发绑定（不写 running）、
/// 不写 `tasks` / launch_history、不通告。
#[tokio::test]
async fn a_fence_lost_during_create_kills_the_session_and_writes_nothing() {
    let fx = fixture();
    let hosts = Hosts::new();
    let binding = dispatch_binding(&fx);
    let mut env = FakeEnv::new(FakeBackend::default(), TerminalBackendKind::InProcess);
    let b = hosts.b.clone();
    env.on_create = Some(Box::new(move || Hosts::take_over(&b)));
    let env = Arc::new(env);

    let error = launch(
        &fx,
        &env,
        fenced_spec(&fx, &binding, hosts.fence_of_a(true)),
    )
    .await
    .expect_err("fenced");
    let LaunchError::Fenced {
        stage,
        session_id,
        kill_error,
        ..
    } = &error
    else {
        panic!("expected Fenced, got {error:?}");
    };
    assert_eq!(*stage, FenceStage::AfterCreate);
    assert_eq!(session_id.as_deref(), Some("sess-1"));
    assert_eq!(*kill_error, None);
    assert_eq!(*env.fake_backend().kills.lock().unwrap(), ["sess-1"]);
    assert_eq!(
        env.steps(),
        [
            "step:resolve_context",
            "step:replay_account",
            "step:fence_before_create",
            "create",
            "step:fence_after_create",
        ]
    );
    let message = error.mcp_message();
    assert_eq!(clean_fenced_launch_epoch(&message), Some(1), "{message}");
    assert!(!message.contains(LAUNCH_FENCED_UNCLEAN_MARKER));
    let after = binding_now(&fx, &binding.id);
    assert_eq!(after.session_id, None, "running must not be written");
    assert_eq!(after.status, TaskBindingStatus::Pending);
    assert!(fx.ctx.tasks.lock().unwrap().is_empty());
    assert!(env.announced().is_empty());
}

/// 补偿失败（kill 出错）：错误换成 unclean 标记，恢复不得据此重派。
#[tokio::test]
async fn a_failed_compensation_is_reported_unclean() {
    let fx = fixture();
    let hosts = Hosts::new();
    let binding = dispatch_binding(&fx);
    let backend = FakeBackend {
        kill_error: Some("pty gone wrong".into()),
        ..FakeBackend::default()
    };
    let mut env = FakeEnv::new(backend, TerminalBackendKind::InProcess);
    let b = hosts.b.clone();
    env.on_create = Some(Box::new(move || Hosts::take_over(&b)));
    let env = Arc::new(env);

    let error = launch(
        &fx,
        &env,
        fenced_spec(&fx, &binding, hosts.fence_of_a(true)),
    )
    .await
    .expect_err("fenced");
    let message = error.mcp_message();
    assert!(message.contains(LAUNCH_FENCED_UNCLEAN_MARKER), "{message}");
    assert!(!message.contains(LAUNCH_FENCED_MARKER), "{message}");
    assert!(env.announced().is_empty());
}

/// `leaseEnforce` 关：同样的接管只记日志，启动与今天完全一样（会话保留、绑定 running、通告）。
#[tokio::test]
async fn enforce_off_only_logs_a_lost_fence() {
    let fx = fixture();
    let hosts = Hosts::new();
    let binding = dispatch_binding(&fx);
    let mut env = FakeEnv::new(FakeBackend::default(), TerminalBackendKind::InProcess);
    let b = hosts.b.clone();
    env.on_create = Some(Box::new(move || Hosts::take_over(&b)));
    let env = Arc::new(env);

    let outcome = launch(
        &fx,
        &env,
        fenced_spec(&fx, &binding, hosts.fence_of_a(false)),
    )
    .await
    .expect("enforce off never blocks");
    assert!(env.fake_backend().kills.lock().unwrap().is_empty());
    assert_eq!(env.announced().len(), 1);
    let after = binding_now(&fx, &binding.id);
    assert_eq!(after.session_id, Some(outcome.session_id));
    assert_eq!(after.status, TaskBindingStatus::Running);

    // Lost before create, too: still launches.
    let fence = hosts.fence_of_a(false);
    let env = in_process_env();
    launch(&fx, &env, fenced_spec(&fx, &dispatch_binding(&fx), fence))
        .await
        .expect("enforce off never blocks before create");
    assert_eq!(env.creates().len(), 1);
}

/// fence 查的是 job 捕获的 epoch，不是缓存：A 释放后重新拿到更新的 epoch，旧 job 的 fence
/// 仍然失效。
#[tokio::test]
async fn the_check_uses_the_captured_epoch_not_the_cache() {
    let fx = fixture();
    let hosts = Hosts::new();
    let stale = hosts.fence_of_a(true);
    assert!(hosts.a.release_unclean().expect("release"));
    assert!(matches!(
        hosts.a.acquire().expect("reacquire"),
        AcquireOutcome::Acquired(_)
    ));
    assert_ne!(hosts.a.fence().expect("held").epoch, stale.epoch());
    let env = in_process_env();
    let error = launch(&fx, &env, fenced_spec(&fx, &dispatch_binding(&fx), stale))
        .await
        .expect_err("stale epoch");
    assert!(matches!(error, LaunchError::Fenced { .. }));
    assert!(env.creates().is_empty());
}

fn taking_over_during_create(backend: FakeBackend, hosts: &Hosts) -> Arc<FakeEnv> {
    let mut env = FakeEnv::new(backend, TerminalBackendKind::InProcess);
    let b = hosts.b.clone();
    env.on_create = Some(Box::new(move || Hosts::take_over(&b)));
    Arc::new(env)
}

/// Review MUST-FIX 1: with `leaseEnforce` off nothing may sit between creating the
/// session and attaching the dispatch binding. The lease database is held locked,
/// so any fence read on the critical path would stall the launch; the attach must
/// still happen, a worker exiting at once must have its exit recorded exactly as
/// without a fence, and the observation log runs later, off the path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enforce_off_reads_no_lease_between_create_and_attach() {
    let fx = fixture();
    let hosts = Hosts::new();
    let fence = hosts.fence_of_a(false);
    let binding = dispatch_binding(&fx);
    let env = in_process_env();

    let lease_db = hosts.db.clone();
    let held = std::thread::Builder::new()
        .name("hold-lease-db".into())
        .spawn(move || {
            let _guard = lease_db.connection().expect("lock lease db");
            std::thread::sleep(std::time::Duration::from_millis(1500));
        })
        .expect("spawn");
    std::thread::sleep(std::time::Duration::from_millis(50));

    let outcome = tokio::time::timeout(
        std::time::Duration::from_millis(1000),
        launch(&fx, &env, fenced_spec(&fx, &binding, fence)),
    )
    .await
    .expect("an unenforced fence must not delay the launch")
    .expect("launch");
    assert!(
        !env.steps().iter().any(|step| step.contains("fence")),
        "{:?}",
        env.steps()
    );
    let attached = binding_now(&fx, &binding.id);
    assert_eq!(
        attached.session_id.as_deref(),
        Some(outcome.session_id.as_str())
    );
    assert_eq!(attached.status, TaskBindingStatus::Running);

    // The worker exits right away: recorded against the attached binding.
    fx.ctx
        .task_binding_service
        .record_terminal_exit(&outcome.session_id, 1)
        .expect("record exit");
    assert_eq!(
        binding_now(&fx, &binding.id).status,
        TaskBindingStatus::Failed
    );
    held.join().expect("join");
}

/// Review MUST-FIX 2: a kill whose exit was not observed is unclean; recovery must
/// not re-dispatch on it.
#[tokio::test]
async fn an_unconfirmed_exit_is_unclean() {
    let fx = fixture();
    let hosts = Hosts::new();
    let binding = dispatch_binding(&fx);
    let env = taking_over_during_create(
        FakeBackend {
            kill_confirmation: Some(KillConfirmation::Unconfirmed("still there".into())),
            ..FakeBackend::default()
        },
        &hosts,
    );
    let error = launch(
        &fx,
        &env,
        fenced_spec(&fx, &binding, hosts.fence_of_a(true)),
    )
    .await
    .expect_err("fenced");
    let message = error.mcp_message();
    assert!(message.contains(LAUNCH_FENCED_UNCLEAN_MARKER), "{message}");
    assert!(message.contains("still there"), "{message}");
    assert_eq!(clean_fenced_launch_epoch(&message), None);
    assert_eq!(*env.fake_backend().kills.lock().unwrap(), ["sess-1"]);
}

/// Review SHOULD-FIX 5: the deferred prompt is not pasted into a session whose
/// launch lost the lease; the session is compensated instead.
#[tokio::test]
async fn a_fence_lost_before_pasting_kills_without_pasting() {
    let fx = fixture();
    let hosts = Hosts::new();
    let binding = dispatch_binding(&fx);
    let env = taking_over_during_create(
        FakeBackend {
            paste_ready: true,
            ..FakeBackend::default()
        },
        &hosts,
    );
    let mut spec = fenced_spec(&fx, &binding, hosts.fence_of_a(true));
    spec.prompt = Some("a\nb".into());
    let error = launch(&fx, &env, spec).await.expect_err("fenced");
    assert!(
        matches!(
            &error,
            LaunchError::Fenced {
                stage: FenceStage::BeforePaste,
                kill_error: None,
                ..
            }
        ),
        "{error:?}"
    );
    assert!(env.fake_backend().submits.lock().unwrap().is_empty());
    assert_eq!(*env.fake_backend().kills.lock().unwrap(), ["sess-1"]);
    assert_eq!(binding_now(&fx, &binding.id).session_id, None);
}

/// Review SHOULD-FIX 5: a paste that fails after the lease moved still runs the
/// post-check: the session is compensated and the error is fenced, not a plain
/// create failure that leaves the session alive.
#[tokio::test]
async fn a_failed_paste_still_runs_the_post_check() {
    let fx = fixture();
    let hosts = Hosts::new();
    let b = hosts.b.clone();
    let env = Arc::new(FakeEnv::new(
        FakeBackend {
            paste_ready: true,
            submit_error: Some("paste broke".into()),
            on_submit: Some(Box::new(move || Hosts::take_over(&b))),
            ..FakeBackend::default()
        },
        TerminalBackendKind::InProcess,
    ));
    let binding = dispatch_binding(&fx);
    let mut spec = fenced_spec(&fx, &binding, hosts.fence_of_a(true));
    spec.prompt = Some("a\nb".into());
    let error = launch(&fx, &env, spec).await.expect_err("fenced");
    assert!(
        matches!(
            &error,
            LaunchError::Fenced {
                stage: FenceStage::AfterCreate,
                kill_error: None,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(*env.fake_backend().kills.lock().unwrap(), ["sess-1"]);

    // The lease still held: the paste failure stays a create failure, as before.
    let fresh = Hosts::new();
    let env = Arc::new(FakeEnv::new(
        FakeBackend {
            paste_ready: true,
            submit_error: Some("paste broke".into()),
            ..FakeBackend::default()
        },
        TerminalBackendKind::InProcess,
    ));
    let mut spec = fenced_spec(&fx, &dispatch_binding(&fx), fresh.fence_of_a(true));
    spec.prompt = Some("a\nb".into());
    let error = launch(&fx, &env, spec).await.expect_err("paste failed");
    assert!(
        matches!(error, LaunchError::CreateSession { .. }),
        "{error:?}"
    );
    assert!(env.fake_backend().kills.lock().unwrap().is_empty());
}

/// Review SHOULD-FIX 5: when paste readiness times out, a launch that lost the
/// lease does not create the retry session; the first one is left for the
/// pipeline to compensate.
#[tokio::test]
async fn a_fence_lost_before_the_paste_retry_creates_no_second_session() {
    let hosts = Hosts::new();
    let env = taking_over_during_create(FakeBackend::default(), &hosts);
    let fence = hosts.fence_of_a(true);
    let error = launch_session_fenced(
        env.clone(),
        None,
        bare_request(),
        Some("a\nb".into()),
        std::time::Duration::from_millis(20),
        Some(&fence),
    )
    .await
    .expect_err("fenced");
    assert_eq!(
        error,
        LaunchSessionError::Fenced {
            stage: FenceStage::BeforeRetry,
            reason: error_reason(&error),
            live: Some("sess-1".into()),
        }
    );
    assert_eq!(env.creates().len(), 1, "no retry session");
    assert!(env.fake_backend().kills.lock().unwrap().is_empty());

    // Unfenced: the retry happens as before.
    let env = in_process_env();
    launch_session_fenced(
        env.clone(),
        None,
        bare_request(),
        Some("a\nb".into()),
        std::time::Duration::from_millis(20),
        None,
    )
    .await
    .expect("retry");
    assert_eq!(env.creates().len(), 2);
}

fn error_reason(error: &LaunchSessionError) -> String {
    match error {
        LaunchSessionError::Fenced { reason, .. } => reason.clone(),
        other => panic!("not fenced: {other:?}"),
    }
}

fn bare_request() -> CoreCreateSessionRequest {
    serde_json::from_value(serde_json::json!({"projectPath": "/repo", "cols": 120, "rows": 30}))
        .expect("request")
}

/// Review round 2, MUST-FIX 3: an enforced paste-timeout retry tears the first
/// session down with a *confirmed* exit, then re-checks ownership right before
/// the retry create.
#[tokio::test]
async fn an_enforced_paste_retry_confirms_teardown_and_rechecks_before_creating() {
    // Teardown not confirmed (lease still held): no second session; the first
    // session is reported so the pipeline's post-check stays responsible for it.
    let hosts = Hosts::new();
    let env = Arc::new(FakeEnv::new(
        FakeBackend {
            kill_confirmation: Some(KillConfirmation::Unconfirmed("still there".into())),
            ..FakeBackend::default()
        },
        TerminalBackendKind::InProcess,
    ));
    let fence = hosts.fence_of_a(true);
    let error = launch_session_fenced(
        env.clone(),
        None,
        bare_request(),
        Some("a\nb".into()),
        std::time::Duration::from_millis(20),
        Some(&fence),
    )
    .await
    .expect_err("unconfirmed teardown");
    assert!(
        matches!(&error, LaunchSessionError::FailedWithSession { session_id, error }
            if session_id == "sess-1" && error.contains("still there")),
        "{error:?}"
    );
    assert_eq!(env.creates().len(), 1, "no retry session");

    // The lease moves while the first session is torn down (confirmed): the
    // re-check stops the retry; nothing of this launch is alive.
    let hosts = Hosts::new();
    let b = hosts.b.clone();
    let env = Arc::new(FakeEnv::new(
        FakeBackend {
            on_kill: Some(Box::new(move || Hosts::take_over(&b))),
            ..FakeBackend::default()
        },
        TerminalBackendKind::InProcess,
    ));
    let fence = hosts.fence_of_a(true);
    let error = launch_session_fenced(
        env.clone(),
        None,
        bare_request(),
        Some("a\nb".into()),
        std::time::Duration::from_millis(20),
        Some(&fence),
    )
    .await
    .expect_err("fenced before the retry create");
    assert!(
        matches!(
            &error,
            LaunchSessionError::Fenced {
                stage: FenceStage::BeforeRetry,
                live: None,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(env.creates().len(), 1, "no retry session");
    assert_eq!(*env.fake_backend().kills.lock().unwrap(), ["sess-1"]);
}

/// A handover refusal of the paste-timeout retry create, after the first session
/// was confirmed dead, is a clean `before_retry` fence like the first create's.
#[tokio::test]
async fn a_handover_refusal_of_the_retry_create_is_a_clean_fence() {
    let refusal = handover_refused_before_create("the host is draining").to_string();
    for (enforce, clean) in [(true, true), (false, false)] {
        let hosts = Hosts::new();
        let env = in_process_env();
        {
            let mut outcomes = env.outcomes.lock().unwrap();
            outcomes.push_back(Ok("sess-1".into()));
            outcomes.push_back(Err(refusal.clone()));
        }
        let fence = hosts.fence_of_a(enforce);
        let error = launch_session_fenced(
            env.clone(),
            None,
            bare_request(),
            Some("a\nb".into()),
            std::time::Duration::from_millis(20),
            Some(&fence),
        )
        .await
        .expect_err("retry refused");
        if clean {
            assert!(
                matches!(
                    &error,
                    LaunchSessionError::Fenced {
                        stage: FenceStage::BeforeRetry,
                        live: None,
                        ..
                    }
                ),
                "{error:?}"
            );
        } else {
            assert!(matches!(&error, LaunchSessionError::Failed(_)), "{error:?}");
        }
        assert_eq!(env.creates().len(), 2);
    }
}

/// Review round 2, MUST-FIX 3, through the pipeline: teardown unconfirmed and the
/// lease moved meanwhile ends UNCLEAN, never with a clean head.
#[tokio::test]
async fn an_unconfirmed_retry_teardown_never_ends_clean() {
    let fx = fixture();
    let hosts = Hosts::new();
    let b = hosts.b.clone();
    let env = Arc::new(FakeEnv::new(
        FakeBackend {
            kill_confirmation: Some(KillConfirmation::Unconfirmed("still there".into())),
            on_kill: Some(Box::new(move || {
                let _ = b.acquire();
            })),
            ..FakeBackend::default()
        },
        TerminalBackendKind::InProcess,
    ));
    let fence = hosts.fence_of_a(true);
    let error = match launch_session_fenced(
        env.clone(),
        None,
        bare_request(),
        Some("a\nb".into()),
        std::time::Duration::from_millis(20),
        Some(&fence),
    )
    .await
    {
        Err(LaunchSessionError::FailedWithSession { session_id, .. }) => {
            // What the pipeline does next: its post-check compensates.
            let service = LaunchService::new(fx.ctx.clone(), env.clone());
            service
                .fence_after_create(&fence, FenceStage::AfterCreate, &session_id)
                .await
                .expect_err("lease moved")
        }
        other => panic!("expected FailedWithSession, got {other:?}"),
    };
    let message = error.mcp_message();
    assert!(message.contains(LAUNCH_FENCED_UNCLEAN_MARKER), "{message}");
    assert_eq!(clean_fenced_launch_epoch(&message), None);
    assert_eq!(env.creates().len(), 1);
}

/// A host that refuses before creating anything because its term is draining or
/// over reports an enforced launch as a clean `before_create` fence, so workflow
/// recovery re-dispatches it instead of failing the task. Unenforced launches and
/// other create errors keep the ordinary failure.
#[tokio::test]
async fn a_handover_refusal_before_create_is_a_clean_fence() {
    let refusal = handover_refused_before_create("the host is draining").to_string();
    assert!(
        refusal.starts_with(HANDOVER_REFUSED_BEFORE_CREATE),
        "{refusal}"
    );
    let fx = fixture();
    let hosts = Hosts::new();
    let binding = dispatch_binding(&fx);
    let env = in_process_env();
    env.outcomes.lock().unwrap().push_back(Err(refusal.clone()));
    let error = launch(
        &fx,
        &env,
        fenced_spec(&fx, &binding, hosts.fence_of_a(true)),
    )
    .await
    .expect_err("refused");
    assert!(
        matches!(
            &error,
            LaunchError::Fenced {
                stage: FenceStage::BeforeCreate,
                session_id: None,
                kill_error: None,
                ..
            }
        ),
        "{error:?}"
    );
    let epoch = hosts.a.fence().expect("held").epoch;
    assert_eq!(clean_fenced_launch_epoch(&error.mcp_message()), Some(epoch));

    for (enforce, outcome) in [(false, refusal.clone()), (true, "spawn failed".to_string())] {
        let env = in_process_env();
        env.outcomes.lock().unwrap().push_back(Err(outcome));
        let error = launch(
            &fx,
            &env,
            fenced_spec(&fx, &dispatch_binding(&fx), hosts.fence_of_a(enforce)),
        )
        .await
        .expect_err("failed");
        assert!(
            matches!(error, LaunchError::CreateSession { .. }),
            "{error:?}"
        );
    }
}
