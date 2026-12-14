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
        Self { a, b }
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
    assert!(message.contains(LAUNCH_FENCED_MARKER), "{message}");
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
