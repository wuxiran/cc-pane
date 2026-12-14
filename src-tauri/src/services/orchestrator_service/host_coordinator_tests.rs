//! 桌面宿主协调的测试：纯判定 + 假世界上的循环 + 真实 data.db 上 daemon（follower）与桌面
//! 的租约交接。都不绑端口。

use super::*;
use cc_panes_core::models::orchestration_lease::{LeaseOwner, LeaseOwnerKind};
use cc_panes_core::repository::Database;
use cc_panes_core::services::DaemonOrchestratorStatus;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-14T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn row(owner: Option<&str>, heartbeat: DateTime<Utc>) -> LeaseRow {
    LeaseRow {
        name: ORCHESTRATION_LEASE_NAME.to_string(),
        owner_id: owner.map(str::to_string),
        owner_kind: owner.map(|_| "daemon".to_string()),
        pid: None,
        started_at: None,
        epoch: 3,
        heartbeat_at: cc_panes_core::models::orchestration_lease::lease_timestamp(heartbeat),
        protocol: 1,
        released_clean: true,
    }
}

fn status(capable: bool, detail: Option<DaemonOrchestratorStatus>) -> TerminalDaemonStatus {
    // An older daemon's payload: only the fields every version has always sent.
    let mut value = serde_json::json!({
        "status": "ok",
        "version": "0.13.0",
        "pid": 1,
        "addr": "127.0.0.1:1",
        "startedAt": 1,
        "sessionCount": 0
    });
    if capable {
        value["capabilities"] = serde_json::json!([DAEMON_CAPABILITY_ORCHESTRATOR_HOST]);
    }
    if let Some(detail) = detail {
        value["orchestrator"] = serde_json::to_value(detail).unwrap();
    }
    serde_json::from_value(value).expect("older daemons omit every field")
}

fn detail(phase: &str, reason: Option<&str>, host: bool) -> DaemonOrchestratorStatus {
    DaemonOrchestratorStatus {
        enabled: true,
        eligible: true,
        host,
        phase: phase.to_string(),
        reason: reason.map(str::to_string),
        ..DaemonOrchestratorStatus::default()
    }
}

#[test]
fn daemon_hints_are_read_from_the_status() {
    assert_eq!(daemon_hint(None), DaemonHint::Absent);
    assert_eq!(
        daemon_hint(Some(Err("timeout".into()))),
        DaemonHint::Unreachable
    );
    assert_eq!(
        daemon_hint(Some(Ok(status(false, None)))),
        DaemonHint::Legacy
    );
    // A detail without the capability is not trusted.
    assert_eq!(
        daemon_hint(Some(Ok(status(false, Some(detail("hosting", None, true)))))),
        DaemonHint::Legacy
    );
    assert_eq!(
        daemon_hint(Some(Ok(status(
            true,
            Some(DaemonOrchestratorStatus::disabled("notRequested"))
        )))),
        DaemonHint::NotEligible
    );
    for (phase, reason, host, hint) in [
        ("hosting", None, true, DaemonHint::Eligible),
        ("starting", None, false, DaemonHint::Eligible),
        ("acquiring", None, false, DaemonHint::Eligible),
        ("binding", None, false, DaemonHint::Eligible),
        (
            "standby",
            Some("awaitingHello"),
            false,
            DaemonHint::Eligible,
        ),
        (
            "standby",
            Some("legacyDesktop"),
            false,
            DaemonHint::NotEligible,
        ),
        (
            "standby",
            Some("newerDesktop:2"),
            false,
            DaemonHint::NotEligible,
        ),
        (
            "standby",
            Some("switchDesktop"),
            false,
            DaemonHint::NotEligible,
        ),
        (
            "standby",
            Some("schemaNewer:60"),
            false,
            DaemonHint::NotEligible,
        ),
        ("bindFailed", None, false, DaemonHint::NotEligible),
        ("stopped", None, false, DaemonHint::NotEligible),
    ] {
        assert_eq!(
            daemon_hint(Some(Ok(status(true, Some(detail(phase, reason, host)))))),
            hint,
            "{phase} {reason:?}"
        );
    }
}

#[test]
fn decide_respects_a_live_lease_and_defers_to_a_daemon_that_may_host() {
    let window = Duration::from_secs(10);
    let live = row(Some("daemon-1-2"), now());
    let expired = row(Some("daemon-1-2"), now() - chrono::Duration::seconds(31));
    let free = row(None, now());
    let mine = row(Some("app-me"), now());
    for hint in [
        DaemonHint::Absent,
        DaemonHint::Legacy,
        DaemonHint::NotEligible,
        DaemonHint::Eligible,
        DaemonHint::Unreachable,
    ] {
        assert_eq!(
            decide(Some(&live), "app-me", now(), hint, window * 5, window),
            Step::Wait("leaseHeld"),
            "a live lease always wins ({hint:?})"
        );
        assert_eq!(
            decide(Some(&mine), "app-me", now(), hint, Duration::ZERO, window),
            Step::Acquire,
            "our own row is a renewal ({hint:?})"
        );
    }
    for vacant in [Some(&free), Some(&expired), None] {
        for hint in [
            DaemonHint::Absent,
            DaemonHint::Legacy,
            DaemonHint::NotEligible,
        ] {
            assert_eq!(
                decide(vacant, "app-me", now(), hint, Duration::ZERO, window),
                Step::Acquire
            );
        }
        assert_eq!(
            decide(
                vacant,
                "app-me",
                now(),
                DaemonHint::Eligible,
                window / 2,
                window
            ),
            Step::Wait("daemonMayHost")
        );
        assert_eq!(
            decide(
                vacant,
                "app-me",
                now(),
                DaemonHint::Unreachable,
                window / 2,
                window
            ),
            Step::Wait("daemonUnreachable")
        );
        for hint in [DaemonHint::Eligible, DaemonHint::Unreachable] {
            assert_eq!(
                decide(vacant, "app-me", now(), hint, window, window),
                Step::Acquire,
                "the desktop takes over once the defer window has passed"
            );
        }
    }
}

type PollAction = Box<dyn FnOnce(&FakeWorld) + Send>;

struct FakeWorld {
    row: Mutex<Option<LeaseRow>>,
    hint: Mutex<DaemonHint>,
    acquire_ok: Mutex<bool>,
    acquires: AtomicUsize,
    abandoned: AtomicUsize,
    /// 申请时执行的动作（模拟申请期间到达的取消）。
    on_acquire: Mutex<Option<PollAction>>,
    polls: AtomicUsize,
    /// 第 n 次看租约时执行的动作（模拟 daemon 退出等）。
    on_poll: Mutex<Option<(usize, PollAction)>>,
}

impl FakeWorld {
    fn new(row: Option<LeaseRow>, hint: DaemonHint) -> Self {
        Self {
            row: Mutex::new(row),
            hint: Mutex::new(hint),
            acquire_ok: Mutex::new(true),
            acquires: AtomicUsize::new(0),
            abandoned: AtomicUsize::new(0),
            on_acquire: Mutex::new(None),
            polls: AtomicUsize::new(0),
            on_poll: Mutex::new(None),
        }
    }
}

impl HostWorld for FakeWorld {
    fn own_id(&self) -> String {
        "app-me".to_string()
    }
    fn lease_row(&self) -> Option<LeaseRow> {
        let n = self.polls.fetch_add(1, Ordering::SeqCst) + 1;
        let due = matches!(&*self.on_poll.lock(), Some((at, _)) if *at == n);
        if due {
            let (_, action) = self.on_poll.lock().take().expect("action");
            action(self);
        }
        self.row.lock().clone()
    }
    fn daemon_hint(&self) -> DaemonHint {
        *self.hint.lock()
    }
    fn acquire(&self) -> Option<LeaseFence> {
        self.acquires.fetch_add(1, Ordering::SeqCst);
        if let Some(action) = self.on_acquire.lock().take() {
            action(self);
        }
        self.acquire_ok.lock().then(|| LeaseFence {
            epoch: 4,
            owner_id: "app-me".to_string(),
        })
    }
    fn abandon(&self, _fence: &LeaseFence) {
        self.abandoned.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn without_a_daemon_host_the_desktop_starts_at_once() {
    let world = FakeWorld::new(Some(row(None, Utc::now())), DaemonHint::Absent);
    let (_tx, rx) = mpsc::channel();
    let started = AtomicUsize::new(0);
    let exit = run(&world, &rx, Duration::from_secs(60), DEFER_WINDOW, |_| {
        started.fetch_add(1, Ordering::SeqCst);
        true
    });
    assert_eq!(exit, CoordinatorExit::Started);
    assert_eq!(started.load(Ordering::SeqCst), 1);
    assert_eq!(world.polls.load(Ordering::SeqCst), 1, "no waiting at all");
}

#[test]
fn the_desktop_waits_while_the_daemon_hosts_and_takes_over_when_it_goes_away() {
    let world = FakeWorld::new(
        Some(row(Some("daemon-1-2"), Utc::now())),
        DaemonHint::Eligible,
    );
    // 第 3 次看：daemon 走了（租约释放、状态不再可达 → 不存在）。
    *world.on_poll.lock() = Some((
        3,
        Box::new(|world: &FakeWorld| {
            *world.row.lock() = Some(row(None, Utc::now()));
            *world.hint.lock() = DaemonHint::Absent;
        }),
    ));
    let (_tx, rx) = mpsc::channel();
    let started = AtomicUsize::new(0);
    let exit = run(&world, &rx, Duration::from_millis(5), DEFER_WINDOW, |_| {
        started.fetch_add(1, Ordering::SeqCst);
        true
    });
    assert_eq!(exit, CoordinatorExit::Started);
    assert_eq!(world.polls.load(Ordering::SeqCst), 3);
    assert_eq!(
        world.acquires.load(Ordering::SeqCst),
        1,
        "never acquires a live lease"
    );
}

#[test]
fn a_refused_acquire_never_starts_the_listener() {
    let world = FakeWorld::new(Some(row(None, Utc::now())), DaemonHint::Absent);
    *world.acquire_ok.lock() = false;
    *world.on_poll.lock() = Some((
        4,
        Box::new(|world: &FakeWorld| *world.acquire_ok.lock() = true),
    ));
    let (_tx, rx) = mpsc::channel();
    let started = AtomicUsize::new(0);
    let exit = run(&world, &rx, Duration::from_millis(5), DEFER_WINDOW, |_| {
        started.fetch_add(1, Ordering::SeqCst);
        true
    });
    assert_eq!(exit, CoordinatorExit::Started);
    assert_eq!(world.acquires.load(Ordering::SeqCst), 4);
    assert_eq!(started.load(Ordering::SeqCst), 1);
}

#[test]
fn cancel_stops_a_waiting_coordinator_without_starting() {
    let world = FakeWorld::new(
        Some(row(Some("daemon-1-2"), Utc::now())),
        DaemonHint::Eligible,
    );
    let (tx, rx) = mpsc::channel();
    tx.send(()).unwrap();
    let exit = run(&world, &rx, Duration::from_secs(60), DEFER_WINDOW, |_| {
        panic!("must not start")
    });
    assert_eq!(exit, CoordinatorExit::Cancelled);
    // A dropped handle cancels too.
    let (tx, rx) = mpsc::channel::<()>();
    drop(tx);
    let exit = run(&world, &rx, Duration::from_secs(60), DEFER_WINDOW, |_| {
        panic!("must not start")
    });
    assert_eq!(exit, CoordinatorExit::Cancelled);
}

#[test]
fn an_eligible_daemon_that_never_takes_the_lease_is_overtaken_after_the_window() {
    let world = FakeWorld::new(Some(row(None, Utc::now())), DaemonHint::Eligible);
    let (_tx, rx) = mpsc::channel();
    let window = Duration::from_millis(60);
    let begun = Instant::now();
    let exit = run(&world, &rx, Duration::from_millis(5), window, |_| true);
    assert_eq!(exit, CoordinatorExit::Started);
    assert!(begun.elapsed() >= window, "waited the defer window first");
    assert!(world.polls.load(Ordering::SeqCst) > 1);
}

/// 真实 data.db：daemon 以 follower 持有租约 → 桌面协调器不申请；daemon clean 释放后
/// 桌面申请到更高的 epoch，且之后 `start()` 里同一身份的 S1 租约任务是续租。
#[test]
fn real_lease_handover_from_a_daemon_host_to_the_desktop() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let desktop_db = Arc::new(Database::new(path.clone()).unwrap());
    let follower =
        Database::open_follower(&path, cc_panes_core::repository::daemon_follower_window())
            .unwrap()
            .database;
    let daemon = LeaseService::new(
        LeaseRepository::new(Arc::new(follower)),
        LeaseOwner {
            id: "daemon-7-8".to_string(),
            kind: LeaseOwnerKind::Daemon,
            pid: 7,
            started_at: 8,
            protocol: 1,
        },
    );
    let AcquireOutcome::Acquired(daemon_grant) = daemon.acquire().unwrap() else {
        panic!("daemon acquires the seeded lease");
    };
    let owner = LeaseOwner {
        id: "app-desktop".to_string(),
        kind: LeaseOwnerKind::Desktop,
        pid: 9,
        started_at: 10,
        protocol: 1,
    };
    let repo = LeaseRepository::new(desktop_db.clone());
    let released = Arc::new(Mutex::new(false));
    let world = DesktopWorld {
        lease: Arc::new(LeaseService::new(repo.clone(), owner.clone())),
        repo: repo.clone(),
        daemon_status: {
            let released = released.clone();
            Box::new(move || {
                let phase = if *released.lock() {
                    "stopped"
                } else {
                    "hosting"
                };
                Some(Ok(status(
                    true,
                    Some(detail(phase, None, phase == "hosting")),
                )))
            })
        },
    };
    let (_tx, rx) = mpsc::channel();
    let polls = Arc::new(AtomicUsize::new(0));
    // 让 daemon 在协调器等了一轮之后退出（排空后 clean 释放）。
    let releaser = {
        let released = released.clone();
        let polls = polls.clone();
        let daemon = Arc::new(daemon);
        std::thread::Builder::new()
            .name("test-daemon-exit".into())
            .spawn(move || {
                while polls.load(Ordering::SeqCst) == 0 {
                    std::thread::yield_now();
                }
                assert!(daemon.release().unwrap());
                *released.lock() = true;
            })
            .unwrap()
    };
    let counting = CountingWorld {
        inner: world,
        polls: polls.clone(),
    };
    let exit = run(
        &counting,
        &rx,
        Duration::from_millis(5),
        DEFER_WINDOW,
        |_| true,
    );
    releaser.join().unwrap();
    assert_eq!(exit, CoordinatorExit::Started);
    let row = repo.read(ORCHESTRATION_LEASE_NAME).unwrap().unwrap();
    assert_eq!(row.owner_id.as_deref(), Some("app-desktop"));
    assert_eq!(row.epoch, daemon_grant.fence.epoch + 1);
    // start() 里的 S1 租约任务用同一身份：续租，不开新任期。
    let s1 = LeaseService::new(repo.clone(), owner);
    let AcquireOutcome::Acquired(renewed) = s1.acquire().unwrap() else {
        panic!("same owner renews");
    };
    assert_eq!(renewed.fence.epoch, row.epoch);
}

struct CountingWorld {
    inner: DesktopWorld,
    polls: Arc<AtomicUsize>,
}

impl HostWorld for CountingWorld {
    fn own_id(&self) -> String {
        self.inner.own_id()
    }
    fn lease_row(&self) -> Option<LeaseRow> {
        let row = self.inner.lease_row();
        self.polls.fetch_add(1, Ordering::SeqCst);
        row
    }
    fn daemon_hint(&self) -> DaemonHint {
        self.inner.daemon_hint()
    }
    fn acquire(&self) -> Option<LeaseFence> {
        self.inner.acquire()
    }
    fn abandon(&self, fence: &LeaseFence) {
        self.inner.abandon(fence)
    }
}

// ---- 取消与启动的竞态（must-fix 4） ----

/// 取消在读租约 / 查 daemon 状态时到达：申请之前就停，不申请、不起。
#[test]
fn a_cancel_that_arrives_during_a_status_read_stops_before_acquiring() {
    let world = FakeWorld::new(Some(row(None, Utc::now())), DaemonHint::Absent);
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(Some(tx));
    *world.on_poll.lock() = Some((
        1,
        Box::new(move |_: &FakeWorld| {
            let _ = tx.lock().take().expect("sender").send(());
        }),
    ));
    let exit = run(&world, &rx, Duration::from_secs(60), DEFER_WINDOW, |_| {
        panic!("must not start")
    });
    assert_eq!(exit, CoordinatorExit::Cancelled);
    assert_eq!(world.acquires.load(Ordering::SeqCst), 0);
}

/// 取消在申请期间到达：拿到的租约 unclean 交还，不起。
#[test]
fn a_cancel_that_arrives_during_the_acquire_hands_the_lease_back() {
    let world = FakeWorld::new(Some(row(None, Utc::now())), DaemonHint::Absent);
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(Some(tx));
    *world.on_acquire.lock() = Some(Box::new(move |_: &FakeWorld| {
        let _ = tx.lock().take().expect("sender").send(());
    }));
    let exit = run(&world, &rx, Duration::from_secs(60), DEFER_WINDOW, |_| {
        panic!("must not start")
    });
    assert_eq!(exit, CoordinatorExit::Cancelled);
    assert_eq!(world.acquires.load(Ordering::SeqCst), 1);
    assert_eq!(world.abandoned.load(Ordering::SeqCst), 1);
}

/// `start` 在关停锁下发现已在关停（返回 false）：同样交还租约。
#[test]
fn a_start_refused_by_shutdown_hands_the_lease_back() {
    let world = FakeWorld::new(Some(row(None, Utc::now())), DaemonHint::Absent);
    let (_tx, rx) = mpsc::channel();
    let exit = run(&world, &rx, Duration::from_secs(60), DEFER_WINDOW, |_| {
        false
    });
    assert_eq!(exit, CoordinatorExit::Cancelled);
    assert_eq!(world.abandoned.load(Ordering::SeqCst), 1);
}

/// 起 `start()` 时交出去的就是申请到的那个 fence。
#[test]
fn start_receives_the_acquired_fence() {
    let world = FakeWorld::new(Some(row(None, Utc::now())), DaemonHint::Absent);
    let (_tx, rx) = mpsc::channel();
    let seen = Mutex::new(None);
    let exit = run(
        &world,
        &rx,
        Duration::from_secs(60),
        DEFER_WINDOW,
        |fence| {
            *seen.lock() = Some(fence);
            true
        },
    );
    assert_eq!(exit, CoordinatorExit::Started);
    assert_eq!(seen.lock().as_ref().map(|fence| fence.epoch), Some(4));
}

// ---- auto 任期的守卫（must-fix 1） ----

fn real_term(dir: &tempfile::TempDir) -> (DesktopHostTerm, Arc<Database>) {
    let db = Arc::new(Database::new(dir.path().join("data.db")).unwrap());
    let service = Arc::new(LeaseService::new(
        LeaseRepository::new(db.clone()),
        LeaseOwner {
            id: "app-desktop".to_string(),
            kind: LeaseOwnerKind::Desktop,
            pid: 9,
            started_at: 10,
            protocol: 1,
        },
    ));
    let AcquireOutcome::Acquired(grant) = service.acquire().unwrap() else {
        panic!("acquire");
    };
    (DesktopHostTerm::acquired(service, grant.fence), db)
}

fn steal(db: &Database) {
    db.connection()
        .unwrap()
        .execute(
            "UPDATE orchestration_leases SET owner_id = 'daemon-x', epoch = epoch + 1
             WHERE name = 'orchestration'",
            [],
        )
        .unwrap();
}

/// 发布前 / 起驱动器前的核对查的是数据库：被接管就不放行；默认路径（无任期）恒放行。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_term_guard_checks_the_database_and_passes_the_default_path() {
    assert!(term_still_ours(None, "publication").await);
    let dir = tempfile::tempdir().unwrap();
    let (term, db) = real_term(&dir);
    assert!(term_still_ours(Some(&term), "publication").await);
    steal(&db);
    // 服务里缓存的 fence 还是旧的——核对不能信缓存。
    assert_eq!(term.service.fence(), Some(term.fence.clone()));
    assert!(!term_still_ours(Some(&term), "publication").await);
    assert!(!term_still_ours(Some(&term), "the workflow driver").await);
}

/// 续租失败：先 abort 驱动器（`on_lost`），停止信号随即触发；默认路径只等应用关停。
#[tokio::test]
async fn losing_the_term_stops_the_server_and_the_driver() {
    let (lost_tx, lost_rx) = tokio::sync::watch::channel(false);
    let driver_aborted = Arc::new(AtomicUsize::new(0));
    let aborted = driver_aborted.clone();
    let signal = tokio::spawn(shutdown_or_lost(
        std::future::pending::<()>(),
        Some(lost_rx),
        move || {
            aborted.fetch_add(1, Ordering::SeqCst);
        },
    ));
    lost_tx.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(10), signal)
        .await
        .expect("the server is told to stop")
        .unwrap();
    assert_eq!(driver_aborted.load(Ordering::SeqCst), 1);

    // 默认路径：没有任期，只有应用关停能停。
    let default_path = tokio::spawn(shutdown_or_lost(std::future::pending::<()>(), None, || {
        panic!("no term, nothing to lose")
    }));
    assert!(
        tokio::time::timeout(Duration::from_millis(100), default_path)
            .await
            .is_err(),
        "without a term only the application shutdown stops the server"
    );
}

/// 任期结束时只交还本任期的 fence；已被接管就什么也不改。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ending_a_lost_term_does_not_touch_the_new_holder() {
    let dir = tempfile::tempdir().unwrap();
    let (term, db) = real_term(&dir);
    let heartbeat = spawn_term_heartbeat(Some(&term));
    steal(&db);
    end_term(heartbeat).await;
    let row = LeaseRepository::new(db)
        .read(ORCHESTRATION_LEASE_NAME)
        .unwrap()
        .unwrap();
    assert_eq!(row.owner_id.as_deref(), Some("daemon-x"));
    assert_eq!(row.epoch, term.fence.epoch + 1);
}

// ---- OrchestratorService：关停与协调器启动互斥 ----

fn service_in(dir: &tempfile::TempDir) -> crate::services::OrchestratorService {
    let paths = crate::utils::AppPaths::new(Some(dir.path().to_string_lossy().to_string()));
    crate::services::OrchestratorService::new(&paths)
}

#[test]
fn after_shutdown_the_coordinator_can_neither_register_nor_start() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_in(&dir);
    let (term, _db) = real_term(&dir);
    service.shutdown();
    let (handle, cancelled) = channel();
    assert!(!service.register_host_coordinator(handle));
    assert!(
        cancelled.try_recv().is_ok(),
        "a late handle is cancelled at once"
    );
    let started = AtomicUsize::new(0);
    assert!(!service.start_host_term(term, || {
        started.fetch_add(1, Ordering::SeqCst);
    }));
    assert_eq!(started.load(Ordering::SeqCst), 0);
}

#[test]
fn shutdown_cancels_a_registered_coordinator_and_takes_the_pending_term_path() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_in(&dir);
    let (term, _db) = real_term(&dir);
    let (handle, cancelled) = channel();
    assert!(service.register_host_coordinator(handle));
    assert!(cancelled.try_recv().is_err());
    // start 在锁下拿到任期；start() 里 take_host_term 取到同一个 fence。
    let mut taken = None;
    assert!(service.start_host_term(term.clone(), || {
        taken = service.take_host_term().map(|term| term.fence);
    }));
    assert_eq!(taken, Some(term.fence));
    service.shutdown();
    assert!(cancelled.try_recv().is_ok());
}

// ---- 失去租约时不被长连接拖住（第二轮审阅 MF1） ----

/// 一条一直开着的流式连接（模拟 MCP SSE）不能拖住失去租约后的清理：`on_lost` 立即执行，
/// 服务器在排空上限后被强制收掉。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_stream_does_not_hold_up_cleanup_after_the_lease_is_lost() {
    use std::future::IntoFuture;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let router = axum::Router::new().route(
        "/stream",
        axum::routing::get(|| async {
            let first = futures_util::stream::once(async {
                Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"data: hi\n\n"))
            });
            axum::body::Body::from_stream(futures_util::StreamExt::chain(
                first,
                futures_util::stream::pending(),
            ))
        }),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let (lost_tx, lost_rx) = tokio::sync::watch::channel(false);
    let (cleaned_tx, cleaned_rx) = tokio::sync::oneshot::channel::<()>();
    let drain = Duration::from_secs(3);
    let server = {
        let lost = lost_rx.clone();
        tokio::spawn(async move {
            let signal = shutdown_or_lost(std::future::pending::<()>(), Some(lost), || {});
            serve_term(
                axum::serve(listener, router)
                    .with_graceful_shutdown(signal)
                    .into_future(),
                Some(lost_rx),
                move || {
                    let _ = cleaned_tx.send(());
                },
                drain,
            )
            .await
        })
    };

    // 打开流并读到第一块：连接确实在服务中。
    let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
    client
        .write_all(b"GET /stream HTTP/1.1\r\nhost: x\r\n\r\n")
        .await
        .unwrap();
    let mut seen = Vec::new();
    let mut buf = [0u8; 1024];
    tokio::time::timeout(Duration::from_secs(10), async {
        while !String::from_utf8_lossy(&seen).contains("data: hi") {
            let n = client.read(&mut buf).await.unwrap();
            assert!(n > 0, "stream closed early");
            seen.extend_from_slice(&buf[..n]);
        }
    })
    .await
    .expect("the stream is open");

    let lost_at = Instant::now();
    lost_tx.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(1), cleaned_rx)
        .await
        .expect("cleanup runs at once, not after the drain")
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("the server is force-closed after the drain bound")
        .unwrap();
    assert!(result.is_ok());
    assert!(
        lost_at.elapsed() >= drain,
        "the open stream did get its drain window"
    );
    drop(client);
}

/// S4 × S8a：auto 任期的 workflow 租约就是任期的那个服务，缓存的 fence 是任期 fence；
/// enforce 跟设置走；没有任期时不提供（默认路径由 S1 租约任务提供）。
#[test]
fn an_auto_term_hands_its_own_fence_to_the_workflow_fencing() {
    assert!(term_workflow_lease(None, true).is_none());
    let dir = tempfile::tempdir().unwrap();
    let (term, _db) = real_term(&dir);
    let lease = term_workflow_lease(Some(&term), true).expect("a term fences workflows");
    assert!(Arc::ptr_eq(&lease.service, &term.service));
    assert_eq!(lease.service.fence(), Some(term.fence.clone()));
    assert!(lease.enforce);
    assert!(!term_workflow_lease(Some(&term), false).unwrap().enforce);
}

/// S8b-4：auto 任期的启动恢复按申请到任期的那次 grant 选，不看 enforce——clean 交接
/// 才 `ExclusiveStartup`，前任 unclean 释放（S1 的唯一释放方式）或过期接管都是 `Shared`。
#[test]
fn an_auto_term_starts_shared_unless_inherited_clean() {
    use cc_panes_core::repository::WorkflowRepository;
    use cc_panes_core::services::{RecoveryMode, WorkflowService};
    let startup_mode = |term: &DesktopHostTerm, db: &Arc<Database>, enforce: bool| {
        let workflows = WorkflowService::new(Arc::new(WorkflowRepository::new(db.clone())));
        workflows.set_lease(term_workflow_lease(Some(term), enforce));
        workflows.startup_recovery_mode(RecoveryMode::ExclusiveStartup)
    };
    let owner = |id: &str| LeaseOwner {
        id: id.to_string(),
        kind: LeaseOwnerKind::Daemon,
        pid: 1,
        started_at: 1,
        protocol: 1,
    };

    // 种子行空着且 clean：第一次申请即 clean 交接。
    let dir = tempfile::tempdir().unwrap();
    let (clean, db) = real_term(&dir);
    assert!(clean.exclusive_startup);
    for enforce in [false, true] {
        assert_eq!(
            startup_mode(&clean, &db, enforce),
            RecoveryMode::ExclusiveStartup
        );
    }

    // 前任（daemon 任期）unclean 释放之后桌面申请到任期。
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::new(dir.path().join("data.db")).unwrap());
    let previous = LeaseService::new(LeaseRepository::new(db.clone()), owner("daemon-1"));
    assert!(matches!(
        previous.acquire().unwrap(),
        AcquireOutcome::Acquired(_)
    ));
    assert!(previous.release_unclean().unwrap());
    let service = Arc::new(LeaseService::new(
        LeaseRepository::new(db.clone()),
        owner("app-desktop"),
    ));
    let AcquireOutcome::Acquired(grant) = service.acquire().unwrap() else {
        panic!("acquire");
    };
    let unclean = DesktopHostTerm::acquired(service, grant.fence);
    assert!(!unclean.exclusive_startup);
    for enforce in [false, true] {
        assert_eq!(startup_mode(&unclean, &db, enforce), RecoveryMode::Shared);
    }

    // 前任 clean 释放（排空过的 daemon 任期）：再次可以独占。
    assert!(unclean.service.release_fence(&unclean.fence, true).unwrap());
    let next = Arc::new(LeaseService::new(
        LeaseRepository::new(db.clone()),
        owner("app-desktop-2"),
    ));
    let AcquireOutcome::Acquired(grant) = next.acquire().unwrap() else {
        panic!("acquire after a clean release");
    };
    let handed_over = DesktopHostTerm::acquired(next, grant.fence);
    assert!(handed_over.exclusive_startup);
    assert_eq!(
        startup_mode(&handed_over, &db, false),
        RecoveryMode::ExclusiveStartup
    );
}
