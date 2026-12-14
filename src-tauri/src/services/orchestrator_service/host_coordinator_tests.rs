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
    fn acquire(&self) -> bool {
        self.acquires.fetch_add(1, Ordering::SeqCst);
        *self.acquire_ok.lock()
    }
}

#[test]
fn without_a_daemon_host_the_desktop_starts_at_once() {
    let world = FakeWorld::new(Some(row(None, Utc::now())), DaemonHint::Absent);
    let (_tx, rx) = mpsc::channel();
    let started = AtomicUsize::new(0);
    let exit = run(&world, &rx, Duration::from_secs(60), DEFER_WINDOW, || {
        started.fetch_add(1, Ordering::SeqCst);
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
    let exit = run(&world, &rx, Duration::from_millis(5), DEFER_WINDOW, || {
        started.fetch_add(1, Ordering::SeqCst);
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
    let exit = run(&world, &rx, Duration::from_millis(5), DEFER_WINDOW, || {
        started.fetch_add(1, Ordering::SeqCst);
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
    let exit = run(&world, &rx, Duration::from_secs(60), DEFER_WINDOW, || {
        panic!("must not start")
    });
    assert_eq!(exit, CoordinatorExit::Cancelled);
    // A dropped handle cancels too.
    let (tx, rx) = mpsc::channel::<()>();
    drop(tx);
    let exit = run(&world, &rx, Duration::from_secs(60), DEFER_WINDOW, || {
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
    let exit = run(&world, &rx, Duration::from_millis(5), window, || {});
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
        || {},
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
    fn acquire(&self) -> bool {
        self.inner.acquire()
    }
}
