//! 宿主 supervisor 的集成测试：独立临时数据目录、真实的 data.db（桌面 `Database::new`
//! 迁移到 V53，daemon 以 follower 打开）、真实的编排监听（临时端口）、真实的 manifest。
//! 桌面一方用同一个库上的 `LeaseService`（桌面身份）模拟。
//!
//! 覆盖 docs/123 §7 矩阵 #3–#6、#10 中不需要工具面的部分，以及选举 / 交接、排空后的
//! clean 释放、开关。所有等待都有上限（`until` 10 秒），不靠 sleep 排序；「某事不发生」
//! 用有界窗口断言。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cc_panes_api::control::{ControlDownlink, ControlUplink, HostRole, UiProviderHello};
use cc_panes_core::models::orchestration_lease::{
    AcquireOutcome, LeaseOwner, LeaseOwnerKind, LeaseRow, ORCHESTRATION_LEASE_NAME,
};
use cc_panes_core::models::orchestrator_settings::OrchestratorHostMode;
use cc_panes_core::repository::{Database, LeaseRepository, LATEST_SCHEMA_VERSION};
use cc_panes_core::services::LeaseService;
use cc_panes_core::utils::orchestrator_manifest;
use futures_util::FutureExt;
use parking_lot::Mutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::gate::InflightGate;
use super::supervisor::{HostPhase, HostSnapshot, Release, Supervisor, TermEnding};
use super::*;
use crate::orchestrator_control::{ControlConnection, OrchestratorControl};
use crate::ui_provider::{DirectedQueue, DirectedReceiver};

const WAIT: Duration = Duration::from_secs(10);

pub(super) fn test_timings() -> HostTimings {
    HostTimings {
        poll: Duration::from_millis(20),
        hello_timeout: Duration::from_millis(150),
        bind_retry_delays: vec![Duration::from_millis(20), Duration::from_millis(20)],
        after_bind_failure: Duration::from_millis(50),
        drain_deadline: Duration::from_secs(10),
        listener_stop: Duration::from_secs(2),
        release_wait: Duration::from_secs(5),
        heartbeat: Duration::from_millis(100),
        handover_hold: Duration::from_millis(300),
        term_work_deadline: Duration::from_secs(5),
    }
}

/// 系统分配的临时端口，**连同占位的监听一起**返回：端口在真正要用之前一直被占着，
/// 别的测试（进程）拿不到它。用之前 [`Env::unreserve`]；之后的冲突由 supervisor 的绑定
/// 重试兜住。
pub(super) fn reserve_port() -> (u16, std::net::TcpListener) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    (listener.local_addr().expect("addr").port(), listener)
}

fn free_port() -> u16 {
    reserve_port().0
}

pub(super) fn port_is_free(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

/// 一个独立的数据目录 + 桌面视角的 data.db。
pub(super) struct Env {
    dir: tempfile::TempDir,
    pub(super) db_path: PathBuf,
    pub(super) desktop_db: Arc<Database>,
    pub(super) port: u16,
    reservation: Mutex<Option<std::net::TcpListener>>,
}

impl Env {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("data.db");
        // 桌面打开即迁移（到 V53，租约种子行）。daemon 从不迁移。
        let desktop_db = Arc::new(Database::new(db_path.clone()).expect("desktop db"));
        let (port, reservation) = reserve_port();
        Self {
            dir,
            db_path,
            desktop_db,
            port,
            reservation: Mutex::new(Some(reservation)),
        }
    }

    /// 放开占位，端口交给接下来要绑它的一方。
    fn unreserve(&self) {
        self.reservation.lock().take();
    }

    pub(super) fn data_dir(&self) -> &Path {
        self.dir.path()
    }

    pub(super) fn lease_row(&self) -> LeaseRow {
        LeaseRepository::new(self.desktop_db.clone())
            .read(ORCHESTRATION_LEASE_NAME)
            .expect("read lease")
            .expect("seeded row")
    }

    fn desktop_lease(&self, id: &str) -> LeaseService {
        LeaseService::new(
            LeaseRepository::new(self.desktop_db.clone()),
            LeaseOwner {
                id: id.to_string(),
                kind: LeaseOwnerKind::Desktop,
                pid: 1,
                started_at: 1,
                protocol: 1,
            },
        )
    }

    pub(super) fn manifest(&self) -> Option<serde_json::Value> {
        let text = std::fs::read_to_string(
            self.data_dir()
                .join(orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE),
        )
        .ok()?;
        serde_json::from_str(&text).ok()
    }
}

pub(super) struct Running {
    pub(super) seed: Arc<HostSeed>,
    pub(super) control: Arc<OrchestratorControl>,
    pub(super) gate: Arc<InflightGate>,
    pub(super) mode: Arc<Mutex<OrchestratorHostMode>>,
    pub(super) shutdown: watch::Sender<bool>,
    pub(super) status: watch::Receiver<HostSnapshot>,
    pub(super) task: JoinHandle<()>,
}

pub(super) fn spawn_with(env: &Env, mode: OrchestratorHostMode, timings: HostTimings) -> Running {
    spawn_on(env, mode, timings, Arc::new(OrchestratorControl::default()))
}

pub(super) fn spawn_on(
    env: &Env,
    mode: OrchestratorHostMode,
    timings: HostTimings,
    control: Arc<OrchestratorControl>,
) -> Running {
    spawn_hooked(env, mode, timings, control, TermHooks::default())
}

pub(super) fn spawn_hooked(
    env: &Env,
    mode: OrchestratorHostMode,
    timings: HostTimings,
    control: Arc<OrchestratorControl>,
    hooks: TermHooks,
) -> Running {
    let seed = super::surface_tests::test_seed(env.data_dir()).0;
    spawn_with_seed(env, mode, timings, control, hooks, seed)
}

pub(super) fn spawn_with_seed(
    env: &Env,
    mode: OrchestratorHostMode,
    timings: HostTimings,
    control: Arc<OrchestratorControl>,
    hooks: TermHooks,
    mut seed: Arc<HostSeed>,
) -> Running {
    env.unreserve();
    let mode = Arc::new(Mutex::new(mode));
    let gate = InflightGate::new();
    let reading = mode.clone();
    Arc::get_mut(&mut seed).expect("fresh seed").control = control.clone();
    let ctx = Arc::new(HostContext {
        launch: HostLaunch {
            requested: true,
            port: Some(env.port),
            bind_mode: BindMode::Loopback,
            hard_off: false,
            under_wsl: false,
        },
        timings,
        data_dir: env.data_dir().to_path_buf(),
        db_path: env.db_path.clone(),
        host_mode: Arc::new(move || *reading.lock()),
        control: control.clone(),
        gate: gate.clone(),
        probe: Arc::new(|port, dir| {
            cc_panes_core::services::terminal_service::local_orchestrator_endpoint_reachable(
                port, dir,
            )
        }),
        bind_host: Arc::new(|_, _| "127.0.0.1".to_string()),
        pid: std::process::id(),
        hooks,
        seed: seed.clone(),
    });
    let supervisor = Supervisor::new(ctx);
    let status = supervisor.subscribe();
    let (shutdown, shutdown_rx) = watch::channel(false);
    let task = tokio::spawn(supervisor.run(shutdown_rx));
    Running {
        seed,
        control,
        gate,
        mode,
        shutdown,
        status,
        task,
    }
}

pub(super) fn spawn(env: &Env) -> Running {
    spawn_with(env, OrchestratorHostMode::Auto, test_timings())
}

pub(super) async fn until(
    status: &mut watch::Receiver<HostSnapshot>,
    what: &str,
    mut pred: impl FnMut(&HostSnapshot) -> bool,
) -> HostSnapshot {
    let reached = tokio::time::timeout(WAIT, async {
        status
            .wait_for(|snapshot| pred(snapshot))
            .await
            .map(|snapshot| snapshot.clone())
    })
    .await;
    match reached {
        Ok(Ok(snapshot)) => snapshot,
        _ => panic!(
            "timed out waiting for {what}; last = {:?}",
            *status.borrow()
        ),
    }
}

/// 在有界窗口里断言「没有变成宿主」。
async fn never_hosts_within(status: &mut watch::Receiver<HostSnapshot>, window: Duration) {
    let reached = tokio::time::timeout(window, async {
        status
            .wait_for(|snapshot| matches!(snapshot.phase, HostPhase::Hosting { .. }))
            .await
            .is_ok()
    })
    .await;
    assert!(
        reached.is_err(),
        "daemon must not host; got {:?}",
        *status.borrow()
    );
}

pub(super) fn hosting(snapshot: &HostSnapshot) -> Option<(i64, u16)> {
    match snapshot.phase {
        HostPhase::Hosting { epoch, port, .. } => Some((epoch, port)),
        _ => None,
    }
}

pub(super) async fn wait_hosting(status: &mut watch::Receiver<HostSnapshot>) -> (i64, u16) {
    hosting(&until(status, "hosting", |s| hosting(s).is_some()).await).expect("hosting")
}

pub(super) async fn stop(running: Running) -> HostSnapshot {
    running.shutdown.send(true).expect("supervisor alive");
    tokio::time::timeout(WAIT, running.task)
        .await
        .expect("supervisor stops in time")
        .expect("supervisor task");
    let snapshot = running.status.borrow().clone();
    assert_eq!(snapshot.phase, HostPhase::Stopped);
    snapshot
}

/// 最小 HTTP/1.0 客户端：(状态码, 响应体)。
pub(super) async fn http(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
) -> (u16, String) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let auth = token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    let request =
        format!("{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\n{auth}Content-Length: 0\r\n\r\n");
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut response = Vec::new();
    tokio::time::timeout(WAIT, stream.read_to_end(&mut response))
        .await
        .expect("response in time")
        .expect("read");
    let text = String::from_utf8_lossy(&response).to_string();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .unwrap_or_default();
    (status, body)
}

fn desktop_connection(control: &OrchestratorControl) -> (ControlConnection, DirectedReceiver) {
    let conn_id = control.providers().next_connection_id();
    let (queue, rx) = DirectedQueue::channel(conn_id, 8);
    let conn = ControlConnection {
        conn_id,
        is_desktop: true,
        queue,
    };
    control.connection_opened(&conn);
    (conn, rx)
}

fn hello(control: &OrchestratorControl, conn: &ControlConnection, orchestrator_protocol: u32) {
    hello_with(control, conn, orchestrator_protocol, true);
}

/// `coordinates = false`：S7 首版 / S8a 之前的桌面（发 hello，但会无条件起自己的监听）。
fn hello_with(
    control: &OrchestratorControl,
    conn: &ControlConnection,
    orchestrator_protocol: u32,
    coordinates: bool,
) {
    let mut capabilities = vec![
        "ui_provider_v1".to_string(),
        cc_panes_api::control::capabilities::UI_CALL_HANDSHAKE_V1.to_string(),
    ];
    if coordinates {
        capabilities.push(cc_panes_api::control::capabilities::HOST_COORDINATION_V1.to_string());
    }
    let text = ControlUplink::UiProviderHello(UiProviderHello {
        protocol: 1,
        instance_id: format!("app-test-{}", conn.conn_id),
        capabilities,
        orchestrator_protocol,
        app_version: "test".to_string(),
        bridge_endpoint: None,
    })
    .to_json();
    control.handle_text(conn, &text);
}

fn welcome(
    control: &OrchestratorControl,
    rx: &mut DirectedReceiver,
) -> cc_panes_api::control::UiProviderWelcome {
    let text = rx
        .next(control.providers())
        .now_or_never()
        .flatten()
        .expect("welcome queued");
    match ControlDownlink::parse(&text)
        .expect("parse")
        .expect("protocol v1")
    {
        ControlDownlink::UiProviderWelcome(welcome) => welcome,
        other => panic!("expected welcome, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// 开关（矩阵 #10）
// ---------------------------------------------------------------------------

/// 开关为 `desktop`：daemon 以 `--orchestrator-host` 启动也不申请，租约行、端口、manifest
/// 全都不动。
#[tokio::test]
async fn switch_desktop_never_touches_lease_port_or_manifest() {
    let env = Env::new();
    let before = env.lease_row();
    let mut running = spawn_with(&env, OrchestratorHostMode::Desktop, test_timings());
    until(&mut running.status, "standby(switchDesktop)", |s| {
        s.phase == HostPhase::Standby("switchDesktop".into())
    })
    .await;
    never_hosts_within(&mut running.status, Duration::from_millis(300)).await;
    assert_eq!(env.lease_row(), before, "the lease row is untouched");
    assert!(
        port_is_free(env.port),
        "the orchestrator port is never bound"
    );
    assert!(env.manifest().is_none(), "no manifest is written");
    let detail = running.control.host_link().detail();
    assert!(detail.enabled && !detail.eligible && !detail.host);
    assert_eq!(detail.reason.as_deref(), Some("switchDesktop"));
    let stopped = stop(running).await;
    assert!(stopped.terms.is_empty());
    assert_eq!(env.lease_row(), before);
}

/// 当宿主时开关被切回 `desktop`：排空、退役、释放，然后不再申请。
#[tokio::test]
async fn switching_to_desktop_while_hosting_yields() {
    let env = Env::new();
    let mut running = spawn(&env);
    let (epoch, port) = wait_hosting(&mut running.status).await;
    *running.mode.lock() = OrchestratorHostMode::Desktop;
    let snapshot = until(&mut running.status, "yield on switch", |s| {
        s.terms.len() == 1 && s.phase == HostPhase::Standby("switchDesktop".into())
    })
    .await;
    let term = &snapshot.terms[0];
    assert_eq!(term.epoch, epoch);
    assert_eq!(term.ending, TermEnding::Yielded("switchDesktop".into()));
    assert_eq!(term.release, Release::Clean);
    assert!(port_is_free(port));
    assert!(env.lease_row().owner_id.is_none());
    never_hosts_within(&mut running.status, Duration::from_millis(300)).await;
    stop(running).await;
}

/// 硬关、没有 `--orchestrator-host`、WSL、没有端口：supervisor 根本不起，状态报 disabled。
#[tokio::test]
async fn static_kill_switches_never_start_the_supervisor() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (seed, _) = super::surface_tests::test_seed(dir.path());
    let full = HostArgs {
        orchestrator_host: true,
        orchestrator_port: Some(free_port()),
        orchestrator_bind_mode: BindMode::Loopback,
    };
    let cases = [
        (HostLaunch::from_args(&full, Some("0"), false), "hardOff"),
        (
            HostLaunch::from_args(&full, Some(" OFF "), false),
            "hardOff",
        ),
        (
            HostLaunch::from_args(&HostArgs::default(), None, false),
            "notRequested",
        ),
        (HostLaunch::from_args(&full, None, true), "underWsl"),
        (
            HostLaunch::from_args(
                &HostArgs {
                    orchestrator_port: None,
                    ..full.clone()
                },
                None,
                false,
            ),
            "noPort",
        ),
    ];
    for (launch, code) in cases {
        let control = Arc::new(OrchestratorControl::default());
        let (_tx, rx) = watch::channel(false);
        let handle = start(
            launch,
            dir.path().to_path_buf(),
            dir.path().join("data.db"),
            seed.clone(),
            control.clone(),
            rx,
        );
        assert!(handle.is_none(), "{code}: no supervisor");
        let detail = control.host_link().detail();
        assert_eq!(detail.phase, "disabled");
        assert_eq!(detail.reason.as_deref(), Some(code));
    }
    assert!(
        !dir.path().join("data.db").exists(),
        "a disabled daemon never opens or creates data.db"
    );
    assert!(!hard_off(None));
    assert!(!hard_off(Some("1")));
    assert!(hard_off(Some("false")));
}

// ---------------------------------------------------------------------------
// 无桌面（矩阵 #6）：宿主身份、manifest、占位工具面
// ---------------------------------------------------------------------------

#[tokio::test]
async fn without_a_desktop_the_daemon_hosts_with_a_verifiable_identity() {
    let env = Env::new();
    let mut running = spawn(&env);
    let (epoch, port) = wait_hosting(&mut running.status).await;
    assert_eq!(port, env.port);
    assert_eq!(epoch, 1, "first holder after the V53 seed");

    let row = env.lease_row();
    assert_eq!(row.owner_kind.as_deref(), Some("daemon"));
    assert_eq!(row.epoch, epoch);
    assert_eq!(row.pid, Some(i64::from(std::process::id())));

    // manifest：与桌面同形，pid / startedAt 是本任期的，health 报同一对值。
    let manifest = env.manifest().expect("manifest");
    assert_eq!(manifest["lifecycle"], "ready");
    assert_eq!(manifest["service"], "cc-panes-orchestrator");
    assert_eq!(
        manifest["pid"].as_u64(),
        Some(u64::from(std::process::id()))
    );
    assert_eq!(manifest["startedAt"].as_i64(), row.started_at);
    let (manifest_port, token) =
        orchestrator_manifest::read_active_endpoint(env.data_dir()).expect("endpoint");
    assert_eq!(manifest_port, port);
    let data_dir = env.data_dir().to_path_buf();
    let core_probe = tokio::task::spawn_blocking(move || {
        cc_panes_core::services::terminal_service::local_orchestrator_endpoint_reachable(
            port, &data_dir,
        )
    })
    .await
    .expect("probe");
    assert!(
        core_probe,
        "core health_matches_manifest accepts the daemon host"
    );
    let data_dir = env.data_dir().to_path_buf();
    let discovered = tokio::task::spawn_blocking(move || {
        cc_panes_ctl::discovery::discover_orchestrator_endpoint(&data_dir)
    })
    .await
    .expect("ctl task")
    .expect("ctl validate_identity accepts the daemon host");
    assert_eq!(discovered.pid, std::process::id());
    assert_eq!(
        discovered.identity,
        cc_panes_ctl::discovery::IdentityConfidence::Verified
    );
    assert_eq!(discovered.token, token);

    // REST launch 鉴权用合法 JSON 在 launch_tests 中验证。缺少 JSON 在提取参数时即被拒绝。
    for path in ["/mcp", "/mcp-full"] {
        let (status, _) = http(port, "POST", path, None).await;
        assert_eq!(status, 401, "{path} without a token");
    }
    let (status, _) = http(port, "POST", "/mcp?token=wrong", None).await;
    assert_eq!(status, 401);
    let (status, body) = http(port, "POST", "/api/launch-task", Some(&token)).await;
    assert!(
        matches!(status, 400 | 415 | 422),
        "request without JSON should reach launch validation: {status} {body}"
    );
    let (status, body) = http(port, "GET", "/api/sessions", Some(&token)).await;
    assert_eq!(status, 200, "read-only routes run in the daemon: {body}");
    let (status, _) = http(port, "POST", &format!("/mcp?token={token}"), None).await;
    assert!(
        status != 401 && status != 503,
        "query token is accepted like the desktop's (got {status})"
    );

    // control 快照与 status 细节报 daemon 宿主。
    let host = running.control.host_state();
    assert_eq!(host.role, HostRole::Daemon);
    assert_eq!(host.epoch, Some(epoch as u64));
    assert_eq!(host.port, Some(port));
    let detail = running.control.host_link().detail();
    assert!(detail.host && detail.eligible);
    assert_eq!(detail.lease_epoch, Some(epoch));

    // 关停：clean 交接（种子行是 clean 的、在途为 0）。
    let snapshot = stop(running).await;
    assert_eq!(snapshot.terms.len(), 1);
    let term = &snapshot.terms[0];
    assert_eq!(term.ending, TermEnding::Shutdown);
    assert!(term.inherited_clean && term.drained);
    assert_eq!(term.release, Release::Clean);
    let row = env.lease_row();
    assert!(row.owner_id.is_none() && row.released_clean);
    assert_eq!(row.epoch, epoch, "release keeps the epoch");
    let manifest = env.manifest().expect("manifest kept");
    assert_eq!(manifest["lifecycle"], "stopped");
    assert_eq!(
        orchestrator_manifest::read_endpoint(env.data_dir()).map(|(_, t)| t),
        Some(token),
        "retire keeps the session token for the next host"
    );
    assert!(port_is_free(port));
}

/// 会话 token 沿用上一任宿主（桌面）留下的 manifest：已在运行的 CLI 会话不断联。
#[tokio::test]
async fn the_daemon_reuses_the_previous_hosts_session_token() {
    let env = Env::new();
    let desktop = super::manifest::HostIdentity {
        pid: 4242,
        started_at: 99,
    };
    super::manifest::publish(
        env.data_dir(),
        super::manifest::manifest_value(env.port, "desktop-token", "b", desktop),
    )
    .expect("publish");
    super::manifest::retire(env.data_dir(), desktop).expect("retire");
    let mut running = spawn(&env);
    wait_hosting(&mut running.status).await;
    assert_eq!(
        orchestrator_manifest::read_active_endpoint(env.data_dir()).map(|(_, t)| t),
        Some("desktop-token".to_string())
    );
    stop(running).await;
}

// ---------------------------------------------------------------------------
// 新桌面（矩阵 #3、#4）
// ---------------------------------------------------------------------------

/// 同协议的新桌面：daemon 继续当宿主，welcome 报 `host: daemon` 与租约 epoch；
/// 协议更高的桌面上线：daemon 让出（Q4），它断开之前不再申请。
#[tokio::test]
async fn equal_protocol_keeps_the_daemon_and_a_newer_desktop_takes_precedence() {
    let env = Env::new();
    let mut running = spawn(&env);
    let (epoch, port) = wait_hosting(&mut running.status).await;

    let (same, mut same_rx) = desktop_connection(&running.control);
    hello(&running.control, &same, 1);
    let greeting = welcome(&running.control, &mut same_rx);
    assert!(greeting.accepted);
    assert_eq!(greeting.host, HostRole::Daemon);
    assert_eq!(greeting.lease_epoch, Some(epoch as u64));
    let still = tokio::time::timeout(Duration::from_millis(300), async {
        running
            .status
            .wait_for(|s| !s.terms.is_empty())
            .await
            .is_ok()
    })
    .await;
    assert!(
        still.is_err(),
        "an equal-protocol desktop does not displace the daemon"
    );

    let (newer, _newer_rx) = desktop_connection(&running.control);
    hello(&running.control, &newer, 2);
    let snapshot = until(&mut running.status, "yield to newer desktop", |s| {
        s.terms.len() == 1
    })
    .await;
    assert_eq!(
        snapshot.terms[0].ending,
        TermEnding::Yielded("newerDesktop:2".into())
    );
    assert_eq!(snapshot.terms[0].release, Release::Clean);
    assert!(port_is_free(port));
    never_hosts_within(&mut running.status, Duration::from_millis(300)).await;

    running.control.connection_closed(&newer);
    let (next_epoch, _) = wait_hosting(&mut running.status).await;
    assert_eq!(next_epoch, epoch + 1, "a new term is a new epoch");
    running.control.connection_closed(&same);
    stop(running).await;
}

/// 库比 daemon 的窗口新（矩阵 #4）：不当宿主，租约不动。
#[tokio::test]
async fn a_database_newer_than_the_window_keeps_the_daemon_out() {
    let env = Env::new();
    let newer = LATEST_SCHEMA_VERSION + 1;
    env.desktop_db
        .connection()
        .expect("conn")
        .execute(
            "INSERT INTO schema_migrations (version, description) VALUES (?1, 'test')",
            [newer],
        )
        .expect("bump schema");
    let before = env.lease_row();
    let mut running = spawn(&env);
    until(&mut running.status, "standby(schemaNewer)", |s| {
        s.phase == HostPhase::Standby(format!("schemaNewer:{newer}"))
    })
    .await;
    never_hosts_within(&mut running.status, Duration::from_millis(300)).await;
    assert_eq!(env.lease_row(), before);
    assert!(port_is_free(env.port));
    stop(running).await;
}

/// 当宿主时桌面把库迁出窗口：daemon 让出、关端口、退役 manifest。租约行在新 schema 上
/// 写不进去（follower 窗口外不写），留给 TTL 过期——fail closed。
#[tokio::test]
async fn a_migration_past_the_window_while_hosting_makes_the_daemon_step_down() {
    let env = Env::new();
    let mut running = spawn(&env);
    let (_, port) = wait_hosting(&mut running.status).await;
    let newer = LATEST_SCHEMA_VERSION + 1;
    env.desktop_db
        .connection()
        .expect("conn")
        .execute(
            "INSERT INTO schema_migrations (version, description) VALUES (?1, 'test')",
            [newer],
        )
        .expect("bump schema");
    let snapshot = until(&mut running.status, "step down", |s| s.terms.len() == 1).await;
    let term = &snapshot.terms[0];
    assert!(
        matches!(&term.ending, TermEnding::Yielded(code) if code.starts_with("schemaNewer"))
            || term.ending == TermEnding::LeaseLost,
        "{:?}",
        term.ending
    );
    assert!(
        matches!(term.release, Release::Failed(_) | Release::NotOwned),
        "no write lands outside the window: {:?}",
        term.release
    );
    assert!(port_is_free(port));
    assert_eq!(env.manifest().expect("manifest")["lifecycle"], "stopped");
    never_hosts_within(&mut running.status, Duration::from_millis(300)).await;
    stop(running).await;
}

// ---------------------------------------------------------------------------
// 旧桌面（矩阵 #5）
// ---------------------------------------------------------------------------

/// `kind=desktop` 连接超过 hello 超时不 hello：daemon 让出，断开之前不再申请；桌面
/// 接手又退出（unclean）后 daemon 重新当宿主，epoch 单调递增。
#[tokio::test]
async fn a_legacy_desktop_makes_the_daemon_yield_until_it_disconnects() {
    let env = Env::new();
    let mut running = spawn(&env);
    let (first_epoch, port) = wait_hosting(&mut running.status).await;

    let (legacy, _rx) = desktop_connection(&running.control);
    let snapshot = until(&mut running.status, "yield to legacy desktop", |s| {
        s.terms.len() == 1 && s.phase == HostPhase::Standby("legacyDesktop".into())
    })
    .await;
    assert_eq!(
        snapshot.terms[0].ending,
        TermEnding::Yielded("legacyDesktop".into())
    );
    assert_eq!(snapshot.terms[0].release, Release::Clean);
    assert!(
        port_is_free(port),
        "drained and closed before the legacy desktop retries"
    );

    // 旧桌面接手（这里用桌面身份拿租约代表它）。
    let desktop = env.desktop_lease("app-legacy");
    let AcquireOutcome::Acquired(grant) = desktop.acquire().expect("acquire") else {
        panic!("the yielded lease must be free");
    };
    assert_eq!(grant.fence.epoch, first_epoch + 1);
    assert!(
        grant.allows_exclusive_startup(),
        "a drained daemon hands over clean"
    );
    never_hosts_within(&mut running.status, Duration::from_millis(300)).await;

    // 旧桌面断开，但它的租约还活着：租约是裁决，daemon 拿不到。
    running.control.connection_closed(&legacy);
    until(&mut running.status, "lease refusal", |s| {
        s.lease_refusals > 0
    })
    .await;
    assert!(port_is_free(port), "no lease, no port");

    // 旧桌面退出（S1：unclean 释放）。
    assert!(desktop.release_unclean().expect("release"));
    let (third_epoch, _) = wait_hosting(&mut running.status).await;
    assert_eq!(third_epoch, first_epoch + 2);
    let snapshot = stop(running).await;
    let last = snapshot.terms.last().expect("term");
    assert!(!last.inherited_clean, "took over an unclean release");
    assert_eq!(
        last.release,
        Release::Unclean,
        "an unclean inheritance is passed on unclean even after a full drain"
    );
    assert!(!env.lease_row().released_clean);
}

/// 发了 hello 却没声明 `host_coordination_v1` 的桌面会无条件起自己的监听：daemon 立即
/// 按旧桌面让出（不等 hello 超时），它断开前不再申请。
#[tokio::test]
async fn a_desktop_that_does_not_coordinate_is_yielded_to_like_a_legacy_one() {
    let env = Env::new();
    let timings = HostTimings {
        hello_timeout: Duration::from_secs(3600),
        ..test_timings()
    };
    let mut running = spawn_with(&env, OrchestratorHostMode::Auto, timings);
    let (_, port) = wait_hosting(&mut running.status).await;
    let (old, _rx) = desktop_connection(&running.control);
    hello_with(&running.control, &old, 1, false);
    let snapshot = until(&mut running.status, "yield", |s| s.terms.len() == 1).await;
    assert_eq!(
        snapshot.terms[0].ending,
        TermEnding::Yielded("legacyDesktop".into())
    );
    assert!(port_is_free(port));
    never_hosts_within(&mut running.status, Duration::from_millis(300)).await;
    running.control.connection_closed(&old);
    wait_hosting(&mut running.status).await;
    stop(running).await;
}

/// manifest 显示别的进程（例如不认识租约的旧桌面）正在当宿主且身份探活通过：不去抢。
#[tokio::test]
async fn a_live_foreign_manifest_is_respected() {
    let env = Env::new();
    // 冒充旧桌面宿主：占着端口、health 报与 manifest 一致的身份。
    let foreign = super::manifest::HostIdentity {
        pid: 999_999,
        started_at: 123,
    };
    env.unreserve();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", env.port))
        .await
        .expect("foreign bind");
    // 只答 health 的冒充宿主（S8a 的占位监听已被真实工具面取代）。
    let router = axum::Router::new().route(
        "/api/health",
        axum::routing::get(move || async move {
            axum::Json(serde_json::json!({
                "status": "ok",
                "service": super::manifest::ORCHESTRATOR_SERVICE,
                "pid": foreign.pid,
                "startedAt": foreign.started_at,
            }))
        }),
    );
    let foreign_server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    super::manifest::publish(
        env.data_dir(),
        super::manifest::manifest_value(env.port, "foreign-token", "b", foreign),
    )
    .expect("publish");
    let before = env.lease_row();

    let mut running = spawn(&env);
    until(&mut running.status, "standby(foreignHost)", |s| {
        s.phase == HostPhase::Standby("foreignHost".into())
    })
    .await;
    never_hosts_within(&mut running.status, Duration::from_millis(300)).await;
    assert_eq!(
        env.lease_row(),
        before,
        "never contends while a foreign host is live"
    );

    // 旧桌面退出：manifest 退役、端口释放。
    foreign_server.abort();
    let _ = foreign_server.await;
    super::manifest::retire(env.data_dir(), foreign).expect("retire");
    wait_hosting(&mut running.status).await;
    stop(running).await;
}

// ---------------------------------------------------------------------------
// 选举 / 交接
// ---------------------------------------------------------------------------

/// 桌面持有活租约（不管它绑没绑端口）：daemon 不绑端口、不写 manifest。
#[tokio::test]
async fn the_lease_is_the_arbiter_and_no_lease_means_no_port() {
    let env = Env::new();
    let desktop = env.desktop_lease("app-desktop");
    assert!(matches!(
        desktop.acquire().expect("acquire"),
        AcquireOutcome::Acquired(_)
    ));
    let mut running = spawn(&env);
    until(&mut running.status, "lease refusal", |s| {
        s.lease_refusals >= 2
    })
    .await;
    assert!(port_is_free(env.port));
    assert!(env.manifest().is_none());
    assert!(running.status.borrow().terms.is_empty());
    assert!(desktop.release().expect("release clean"));
    let (epoch, _) = wait_hosting(&mut running.status).await;
    assert_eq!(epoch, 2);
    stop(running).await;
}

const DESKTOP_HOST: super::manifest::HostIdentity = super::manifest::HostIdentity {
    pid: 4242,
    started_at: 7,
};

/// 桌面与 daemon 同时抢：每轮恰好一个宿主，端口只被赢家绑。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn desktop_and_daemon_racing_never_produce_two_hosts() {
    for round in 0..8 {
        let env = Env::new();
        env.unreserve();
        let desktop = Arc::new(env.desktop_lease(&format!("app-race-{round}")));
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let desktop_side = {
            let desktop = desktop.clone();
            let barrier = barrier.clone();
            let port = env.port;
            let data_dir = env.data_dir().to_path_buf();
            tokio::spawn(async move {
                barrier.wait().await;
                // auto 模式桌面的顺序（host_coordinator + start() 的任期守卫）：申请租约 →
                // 绑端口 → 对数据库核对 fence → 发布 manifest。真正的 Tauri `start()` 在 daemon
                // 测试里起不来，这里按同样的顺序、同样的核心调用走一遍。
                tokio::task::spawn_blocking(move || {
                    let Ok(AcquireOutcome::Acquired(grant)) = desktop.acquire() else {
                        return None;
                    };
                    let listener =
                        std::net::TcpListener::bind(("127.0.0.1", port)).expect("winner binds");
                    if !matches!(desktop.holds_fence(&grant.fence), Ok(true)) {
                        return None;
                    }
                    super::manifest::publish(
                        &data_dir,
                        super::manifest::manifest_value(port, "desktop-token", "b", DESKTOP_HOST),
                    )
                    .expect("desktop publishes");
                    Some(listener)
                })
                .await
                .expect("desktop side")
            })
        };
        barrier.wait().await;
        let mut running = spawn(&env);
        let desktop_listener = desktop_side.await.expect("desktop side");
        let snapshot = until(&mut running.status, "race settled", |s| {
            hosting(s).is_some() || s.lease_refusals > 0
        })
        .await;
        let daemon_won = hosting(&snapshot).is_some();
        assert_ne!(
            daemon_won,
            desktop_listener.is_some(),
            "round {round}: exactly one host"
        );
        let row = env.lease_row();
        assert_eq!(row.epoch, 1, "round {round}: one change of holder");
        assert_eq!(
            row.owner_kind.as_deref(),
            Some(if daemon_won { "daemon" } else { "desktop" })
        );
        // 只有赢家发布过 manifest。
        let manifest = env.manifest().expect("the winner published");
        let expected_pid = if daemon_won {
            u64::from(std::process::id())
        } else {
            u64::from(DESKTOP_HOST.pid)
        };
        assert_eq!(
            manifest["pid"].as_u64(),
            Some(expected_pid),
            "round {round}"
        );
        drop(desktop_listener);
        stop(running).await;
    }
}

/// daemon 重启（换代）：旧 daemon 排空后 clean 释放，新 daemon 拿到 epoch + 1，且允许
/// 独占启动；同一个端口可以立即再绑。
#[tokio::test]
async fn a_daemon_restart_hands_over_clean_with_a_higher_epoch() {
    let env = Env::new();
    let mut first = spawn(&env);
    let (first_epoch, port) = wait_hosting(&mut first.status).await;
    let snapshot = stop(first).await;
    assert_eq!(snapshot.terms[0].release, Release::Clean);

    let mut second = spawn(&env);
    let (second_epoch, second_port) = wait_hosting(&mut second.status).await;
    assert_eq!(second_port, port);
    assert_eq!(second_epoch, first_epoch + 1);
    let snapshot = stop(second).await;
    assert!(snapshot.terms[0].inherited_clean);
}

/// 桌面重启：桌面（S1）unclean 释放 → daemon 接手，但不能宣称 clean。
#[tokio::test]
async fn a_desktop_restart_hands_the_host_to_the_daemon_without_claiming_a_drain() {
    let env = Env::new();
    let desktop = env.desktop_lease("app-old-run");
    assert!(matches!(
        desktop.acquire().expect("acquire"),
        AcquireOutcome::Acquired(_)
    ));
    let mut running = spawn(&env);
    until(&mut running.status, "lease refusal", |s| {
        s.lease_refusals > 0
    })
    .await;
    assert!(desktop.release_unclean().expect("desktop exit"));
    let (epoch, _) = wait_hosting(&mut running.status).await;
    assert_eq!(epoch, 2);
    let snapshot = stop(running).await;
    assert!(!snapshot.terms[0].inherited_clean);
    assert_eq!(snapshot.terms[0].release, Release::Unclean);
}

/// 交接请求：让出，保持期内不申请；保持期过后没人接手就重新当宿主。
#[tokio::test]
async fn a_handover_request_yields_and_holds_off_for_the_hold() {
    let env = Env::new();
    let mut running = spawn(&env);
    let (epoch, _) = wait_hosting(&mut running.status).await;
    running.control.host_link().request_handover();
    let snapshot = until(&mut running.status, "handover", |s| s.terms.len() == 1).await;
    assert_eq!(
        snapshot.terms[0].ending,
        TermEnding::Yielded("handoverRequested".into())
    );
    assert_eq!(snapshot.terms[0].release, Release::Clean);
    let (next_epoch, _) = wait_hosting(&mut running.status).await;
    assert_eq!(next_epoch, epoch + 1);
    stop(running).await;
}

/// 模拟别的进程按过期规则接管（epoch + 1，心跳是现在）。
pub(super) fn steal(env: &Env, thief: &str) {
    env.desktop_db
        .connection()
        .expect("conn")
        .execute(
            "UPDATE orchestration_leases SET owner_id = ?1, owner_kind = 'desktop',
                    epoch = epoch + 1, heartbeat_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
             WHERE name = 'orchestration'",
            [thief],
        )
        .expect("steal");
}

/// 租约被外人强行接管：daemon 不等心跳（这里心跳周期 1 小时），下一个周期对数据库核对
/// fence 就停服务——不排空、不释放别人的。
#[tokio::test]
async fn a_stolen_lease_stops_the_host_within_a_poll_not_a_heartbeat() {
    let env = Env::new();
    let timings = HostTimings {
        heartbeat: Duration::from_secs(3600),
        ..test_timings()
    };
    let mut running = spawn_with(&env, OrchestratorHostMode::Auto, timings);
    let (epoch, port) = wait_hosting(&mut running.status).await;
    let token = orchestrator_manifest::read_active_endpoint(env.data_dir())
        .expect("endpoint")
        .1;
    let stolen_at = std::time::Instant::now();
    steal(&env, "thief");
    let snapshot = until(&mut running.status, "lease lost", |s| s.terms.len() == 1).await;
    let reacted = stolen_at.elapsed();
    assert_eq!(snapshot.terms[0].ending, TermEnding::LeaseLost);
    assert!(!snapshot.terms[0].drained);
    assert_eq!(snapshot.terms[0].release, Release::NotOwned);
    assert!(
        reacted < Duration::from_secs(5),
        "a DB fence check per poll (20 ms), not the 1 h heartbeat, ended the term: {reacted:?}"
    );
    // 停了就是停了：不再接请求（端口已关），manifest 已退役，租约仍是接管者的。
    assert!(port_is_free(port));
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err(),
        "the listener is closed"
    );
    let _ = token;
    assert_eq!(env.manifest().expect("manifest")["lifecycle"], "stopped");
    let row = env.lease_row();
    assert_eq!(row.owner_id.as_deref(), Some("thief"));
    assert_eq!(row.epoch, epoch + 1);
    stop(running).await;
}

/// 接管者之后 unclean 释放：daemon 重新申请到的是**新任期**（更高的 epoch、继承 unclean），
/// 关停时按新任期自己的状态释放——不会拿旧任期的 clean 继承去标记新 epoch（§5.2）。
#[tokio::test]
async fn after_a_takeover_the_next_term_carries_the_unclean_state() {
    let env = Env::new();
    let mut running = spawn(&env);
    let (epoch, _) = wait_hosting(&mut running.status).await;
    steal(&env, "thief");
    until(&mut running.status, "lease lost", |s| s.terms.len() == 1).await;
    let thief = cc_panes_core::models::orchestration_lease::LeaseFence {
        epoch: epoch + 1,
        owner_id: "thief".to_string(),
    };
    assert!(env
        .desktop_lease("thief")
        .release_fence(&thief, false)
        .expect("thief exits"));
    let snapshot = until(&mut running.status, "the term ended", |s| {
        s.terms.len() == 1
    })
    .await;
    assert!(
        hosting(&snapshot).is_none(),
        "an ended term is not reported as hosting"
    );
    assert!(!running.control.host_link().detail().host);
    let (next_epoch, _) = wait_hosting(&mut running.status).await;
    assert_eq!(next_epoch, epoch + 2);
    let snapshot = stop(running).await;
    assert_eq!(snapshot.terms.len(), 2);
    assert!(
        snapshot.terms[0].inherited_clean,
        "the first term started from the clean seed"
    );
    let second = &snapshot.terms[1];
    assert_eq!(second.epoch, epoch + 2);
    assert!(!second.inherited_clean);
    assert_eq!(second.release, Release::Unclean);
    assert!(!env.lease_row().released_clean);
}

/// 绑定退避期间租约被接管：不等退避结束，任期立即结束，从不发布 manifest、从不开门。
#[tokio::test]
async fn losing_the_lease_during_bind_backoff_ends_the_term_before_publication() {
    let env = Env::new();
    env.unreserve();
    let squatter = std::net::TcpListener::bind(("127.0.0.1", env.port)).expect("squat");
    let timings = HostTimings {
        bind_retry_delays: vec![Duration::from_secs(60); 4],
        ..test_timings()
    };
    let mut running = spawn_with(&env, OrchestratorHostMode::Auto, timings);
    until(&mut running.status, "first bind attempt failed", |s| {
        s.phase == HostPhase::Binding { attempt: 1 }
    })
    .await;
    steal(&env, "thief");
    drop(squatter);
    // 60 s 的退避里：续租（100 ms）失败就结束，不会熬到下一次绑定。
    let snapshot = until(&mut running.status, "term ended", |s| s.terms.len() == 1).await;
    assert_eq!(snapshot.terms[0].ending, TermEnding::LeaseLost);
    assert_eq!(snapshot.terms[0].release, Release::NotOwned);
    assert!(env.manifest().is_none(), "a lost term never publishes");
    assert!(port_is_free(env.port), "and never binds");
    assert_eq!(env.lease_row().owner_id.as_deref(), Some("thief"));
    stop(running).await;
}

/// 绑定退避期间来了交接请求（或开关被切走）：立即重判、让出，不发布。
#[tokio::test]
async fn a_handover_during_bind_backoff_ends_the_term_before_publication() {
    let env = Env::new();
    env.unreserve();
    let squatter = std::net::TcpListener::bind(("127.0.0.1", env.port)).expect("squat");
    let timings = HostTimings {
        bind_retry_delays: vec![Duration::from_secs(60); 4],
        heartbeat: Duration::from_secs(3600),
        handover_hold: Duration::from_secs(60),
        ..test_timings()
    };
    let mut running = spawn_with(&env, OrchestratorHostMode::Auto, timings);
    until(&mut running.status, "first bind attempt failed", |s| {
        s.phase == HostPhase::Binding { attempt: 1 }
    })
    .await;
    drop(squatter);
    running.control.host_link().request_handover();
    let snapshot = until(&mut running.status, "term ended", |s| s.terms.len() == 1).await;
    assert_eq!(
        snapshot.terms[0].ending,
        TermEnding::Yielded("handoverRequested".into())
    );
    assert_eq!(snapshot.terms[0].release, Release::Clean);
    assert!(env.manifest().is_none());
    assert!(port_is_free(env.port));
    assert!(env.lease_row().owner_id.is_none());
    stop(running).await;
}

/// 端口被第三方占着：5 次（测试里 3 次）都失败后释放租约、报 bindFailed。
#[tokio::test]
async fn bind_failure_releases_the_lease() {
    let env = Env::new();
    env.unreserve();
    let squatter = std::net::TcpListener::bind(("127.0.0.1", env.port)).expect("squat");
    let mut running = spawn(&env);
    let snapshot = until(&mut running.status, "bind failure", |s| !s.terms.is_empty()).await;
    assert_eq!(snapshot.terms[0].ending, TermEnding::BindFailed);
    assert_eq!(snapshot.terms[0].release, Release::Clean);
    assert!(env.lease_row().owner_id.is_none());
    assert!(env.manifest().is_none());
    drop(squatter);
    wait_hosting(&mut running.status).await;
    stop(running).await;
}

// ---------------------------------------------------------------------------
// 排空（S1 留给 S8 的要求：先排空，再 clean 释放）
// ---------------------------------------------------------------------------

#[tokio::test]
async fn release_waits_for_in_flight_work_and_is_clean_after_the_drain() {
    let env = Env::new();
    let mut running = spawn(&env);
    let (epoch, port) = wait_hosting(&mut running.status).await;
    let token = orchestrator_manifest::read_active_endpoint(env.data_dir())
        .expect("endpoint")
        .1;
    let in_flight = running.gate.enter().expect("hosting gate is open");

    running.shutdown.send(true).expect("alive");
    until(&mut running.status, "draining", |s| {
        s.phase == HostPhase::Draining { epoch }
    })
    .await;
    // 排空期间：还是宿主（租约、manifest、监听都在），但不接新的工作。
    let row = env.lease_row();
    assert_eq!(row.owner_kind.as_deref(), Some("daemon"));
    assert_eq!(env.manifest().expect("manifest")["lifecycle"], "ready");
    // 工具调用在 `call_tool` 里进门（MCP 挂载点在 HTTP 层豁免），REST 在 middleware 里进门。
    let (status, body) = http(port, "GET", "/api/projects", Some(&token)).await;
    assert_eq!(status, 503);
    assert!(body.contains(listener::ORCHESTRATOR_HANDOVER), "{body}");
    let (status, _) = http(port, "GET", "/api/health", None).await;
    assert_eq!(status, 200);
    // A level scan can already have been admitted. Let it finish before
    // verifying the exact count held by our request. The gate stays closed.
    tokio::time::timeout(WAIT, async {
        while running.gate.inflight() > 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("background permits drain");
    assert_eq!(running.control.host_link().detail().inflight_launches, 1);

    drop(in_flight);
    tokio::time::timeout(WAIT, running.task)
        .await
        .expect("stops after the drain")
        .expect("task");
    let snapshot = running.status.borrow().clone();
    let term = &snapshot.terms[0];
    assert!(term.drained);
    assert_eq!(term.release, Release::Clean);
    let row = env.lease_row();
    assert!(row.owner_id.is_none() && row.released_clean);
    assert_eq!(env.manifest().expect("manifest")["lifecycle"], "stopped");
    assert!(port_is_free(port));
}

#[tokio::test]
async fn a_drain_that_times_out_releases_unclean() {
    let env = Env::new();
    let timings = HostTimings {
        drain_deadline: Duration::from_millis(200),
        ..test_timings()
    };
    let mut running = spawn_with(&env, OrchestratorHostMode::Auto, timings);
    wait_hosting(&mut running.status).await;
    let stuck = running.gate.enter().expect("open");
    let snapshot = stop(running).await;
    let term = &snapshot.terms[0];
    assert!(!term.drained);
    assert_eq!(term.release, Release::Unclean);
    let row = env.lease_row();
    assert!(row.owner_id.is_none());
    assert!(
        !row.released_clean,
        "an undrained host must not claim a clean handover"
    );
    drop(stuck);
}

/// 桌面读 `/api/daemon/status` 决定要不要等 daemon：supervisor 一建好（第一次判定之前）
/// 就必须报「启动中」，不能还是初始的 `disabled`。current_thread 运行时里 spawn 出去的
/// 任务在测试第一次 await 之前不会跑，所以这里读到的就是 `Supervisor::new` 留下的值。
#[tokio::test]
async fn the_status_says_starting_before_the_first_decision() {
    let env = Env::new();
    let running = spawn(&env);
    let detail = running.control.host_link().detail();
    assert!(detail.enabled);
    assert_eq!(detail.phase, "starting");
    assert!(!detail.host);
    stop(running).await;
}

// ---- 任期窗口里丢租约（第二轮变异检查要求的隔离测试） ----

fn steal_db(db: &Database) {
    db.connection()
        .expect("conn")
        .execute(
            "UPDATE orchestration_leases SET owner_id = 'thief', owner_kind = 'desktop',
                    epoch = epoch + 1, heartbeat_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
             WHERE name = 'orchestration'",
            [],
        )
        .expect("steal");
}

fn stealing_hook(env: &Env) -> Arc<dyn Fn() + Send + Sync> {
    let db = env.desktop_db.clone();
    let once = Arc::new(std::sync::atomic::AtomicBool::new(false));
    Arc::new(move || {
        if !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
            steal_db(&db);
        }
    })
}

/// 心跳 1 h、轮询 1 h：两个周期都靠不上。
fn slow_timings() -> HostTimings {
    HostTimings {
        heartbeat: Duration::from_secs(3600),
        poll: Duration::from_secs(3600),
        ..test_timings()
    }
}

/// 端口绑上之后、发布之前被接管：不发布、不开门。
#[tokio::test]
async fn a_takeover_between_bind_and_publication_never_publishes() {
    let env = Env::new();
    let hooks = TermHooks {
        after_bind: Some(stealing_hook(&env)),
        ..TermHooks::default()
    };
    let mut running = spawn_hooked(
        &env,
        OrchestratorHostMode::Auto,
        slow_timings(),
        Arc::new(OrchestratorControl::default()),
        hooks,
    );
    let snapshot = until(&mut running.status, "term ended", |s| s.terms.len() == 1).await;
    assert_eq!(snapshot.terms[0].ending, TermEnding::LeaseLost);
    assert!(env.manifest().is_none(), "never published");
    assert!(port_is_free(env.port));
    assert!(running.gate.enter().is_none(), "admission never opened");
    stop(running).await;
}

/// 发布之后、开门之前被接管：退役刚发布的 manifest，不开门。
#[tokio::test]
async fn a_takeover_between_publication_and_admission_never_admits() {
    let env = Env::new();
    let hooks = TermHooks {
        after_publish: Some(stealing_hook(&env)),
        ..TermHooks::default()
    };
    let mut running = spawn_hooked(
        &env,
        OrchestratorHostMode::Auto,
        slow_timings(),
        Arc::new(OrchestratorControl::default()),
        hooks,
    );
    let snapshot = until(&mut running.status, "term ended", |s| s.terms.len() == 1).await;
    assert_eq!(snapshot.terms[0].ending, TermEnding::LeaseLost);
    assert_eq!(env.manifest().expect("manifest")["lifecycle"], "stopped");
    assert!(port_is_free(env.port));
    assert!(running.gate.enter().is_none(), "admission never opened");
    stop(running).await;
}

/// 续租失败本身就结束任期，不等下一个周期（这里周期是 1 h）。
#[tokio::test]
async fn a_failed_renewal_ends_the_term_without_waiting_for_a_poll() {
    let env = Env::new();
    let timings = HostTimings {
        heartbeat: Duration::from_millis(50),
        poll: Duration::from_secs(3600),
        ..test_timings()
    };
    let mut running = spawn_with(&env, OrchestratorHostMode::Auto, timings);
    let (_, port) = wait_hosting(&mut running.status).await;
    steal(&env, "thief");
    let snapshot = until(&mut running.status, "term ended", |s| s.terms.len() == 1).await;
    assert_eq!(snapshot.terms[0].ending, TermEnding::LeaseLost);
    assert!(port_is_free(port));
    stop(running).await;
}

// ---------------------------------------------------------------------------
// 任期工作卡住（§8.4d，Codex S8b-1 第二轮）
// ---------------------------------------------------------------------------

/// 任期里一个永远不结束的阻塞读：交接时心跳停了、manifest 退役了，租约**没有**被释放
/// （既不 clean 也不 unclean，留给 TTL），本进程不再参选，状态报 wedged。
#[tokio::test]
async fn a_stuck_term_leaves_the_lease_to_expire_and_never_hosts_again() {
    let env = Env::new();
    let (release, barrier) = std::sync::mpsc::channel::<()>();
    let barrier = Arc::new(parking_lot::Mutex::new(Some(barrier)));
    let (began_tx, began_rx) = std::sync::mpsc::channel::<()>();
    let began_tx = Arc::new(parking_lot::Mutex::new(Some(began_tx)));
    let hooks = TermHooks {
        while_serving: Some(Arc::new(move |handle: &tokio::runtime::Handle| {
            let (Some(barrier), Some(began)) = (barrier.lock().take(), began_tx.lock().take())
            else {
                return;
            };
            drop(handle.spawn_blocking(move || {
                let _ = began.send(());
                let _ = barrier.recv();
            }));
        })),
        ..TermHooks::default()
    };
    let timings = HostTimings {
        term_work_deadline: Duration::from_millis(300),
        ..test_timings()
    };
    let mut running = spawn_hooked(
        &env,
        OrchestratorHostMode::Auto,
        timings,
        Arc::new(OrchestratorControl::default()),
        hooks,
    );
    wait_hosting(&mut running.status).await;
    began_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the stuck read is running");
    running.control.host_link().request_handover();
    let snapshot = until(&mut running.status, "wedged", |s| {
        s.phase == HostPhase::Wedged
    })
    .await;
    assert_eq!(snapshot.terms.len(), 1);
    assert_eq!(snapshot.terms[0].release, Release::Abandoned);
    assert!(!snapshot.terms[0].drained);
    assert_eq!(
        env.manifest().expect("manifest")["lifecycle"],
        "stopped",
        "the manifest is retired right away"
    );
    assert!(port_is_free(env.port));
    // 租约：还是本进程的（没释放），不是 clean；心跳停了（几个周期都不再更新）。
    let held = env.lease_row();
    assert!(
        held.owner_id
            .as_deref()
            .is_some_and(|owner| owner.starts_with("daemon-")),
        "{held:?}"
    );
    assert!(!held.released_clean, "never released as clean");
    assert!(
        running.gate.retired(),
        "a late PTY must not publish under the unexpired fence"
    );
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        env.lease_row().heartbeat_at,
        held.heartbeat_at,
        "the heartbeat has stopped"
    );
    // 交接保持期过了仍然不当宿主。下方饱和测试另验 TTL 接管和再次空出的租约。
    never_hosts_within(&mut running.status, Duration::from_millis(600)).await;
    assert_eq!(running.status.borrow().phase, HostPhase::Wedged);
    assert_eq!(running.status.borrow().terms.len(), 1);
    drop(release);
    // 关停照常结束 supervisor；状态保持 wedged（不是 stopped）。
    running.shutdown.send(true).expect("supervisor alive");
    tokio::time::timeout(WAIT, running.task)
        .await
        .expect("supervisor stops in time")
        .expect("supervisor task");
    assert_eq!(running.status.borrow().phase, HostPhase::Wedged);
}

/// 快路径不变：正常交接时拆除立刻完成，租约 clean 释放，接着还能再当宿主。
#[tokio::test]
async fn a_normal_handover_still_releases_clean_and_hosts_again() {
    let env = Env::new();
    let mut running = spawn(&env);
    let (epoch, _) = wait_hosting(&mut running.status).await;
    let started = std::time::Instant::now();
    running.control.host_link().request_handover();
    let snapshot = until(&mut running.status, "yielded", |s| s.terms.len() == 1).await;
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "teardown did not wait for anything: {:?}",
        started.elapsed()
    );
    assert_eq!(snapshot.terms[0].release, Release::Clean);
    let (next, _) = wait_hosting(&mut running.status).await;
    assert_eq!(next, epoch + 1);
    stop(running).await;
}

/// 同步读会直接卡住 worker（不同于 spawn_blocking）。即使 axum 的 accept 任务连
/// abort 都处理不了，supervisor 也必须能撤下监听、停续约并交给下一任。
#[tokio::test]
async fn saturated_term_workers_cannot_keep_the_port_or_renew_the_lease() {
    let env = Env::new();
    let (started, mut ready) = tokio::sync::mpsc::unbounded_channel();
    let (release, blocked) = std::sync::mpsc::channel::<()>();
    let blocked = Arc::new(Mutex::new(blocked));
    let hooks = TermHooks {
        while_serving: Some(Arc::new(move |handle| {
            for _ in 0..2 {
                let started = started.clone();
                let blocked = blocked.clone();
                drop(handle.spawn(async move {
                    let _ = started.send(());
                    let _ = blocked.lock().recv_timeout(Duration::from_secs(20));
                }));
            }
        })),
        ..TermHooks::default()
    };
    let mut running = spawn_hooked(
        &env,
        OrchestratorHostMode::Auto,
        HostTimings {
            listener_stop: Duration::from_millis(100),
            // 首次续约晚于停监听，且拆除期间足够容纳多次错误的续约。
            heartbeat: Duration::from_millis(500),
            term_work_deadline: Duration::from_millis(200),
            ..test_timings()
        },
        Arc::new(OrchestratorControl::default()),
        hooks,
    );
    let (epoch, _) = wait_hosting(&mut running.status).await;
    for _ in 0..2 {
        tokio::time::timeout(WAIT, ready.recv())
            .await
            .expect("worker scheduled")
            .expect("worker started");
    }
    running.control.host_link().request_handover();
    tokio::time::timeout(Duration::from_secs(2), async {
        while env.manifest().expect("manifest")["lifecycle"] != "stopped" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("manifest retired before waiting for term threads");
    let rebound = std::net::TcpListener::bind(("127.0.0.1", env.port)).expect("listener released");
    let last = env.lease_row();
    let desktop = env.desktop_lease("app-successor");
    assert!(matches!(
        desktop.acquire().unwrap(),
        AcquireOutcome::HeldByOther(_)
    ));
    let snapshot = until(&mut running.status, "wedged", |s| {
        s.phase == HostPhase::Wedged && !s.terms.is_empty()
    })
    .await;
    assert!(!snapshot.eligible);
    assert!(!running.control.host_link().detail().eligible);
    assert_eq!(snapshot.terms[0].release, Release::Abandoned);
    assert_eq!(env.lease_row(), last, "no renewal during teardown");
    // 只回拨临时库的心跳时间，让桌面走真实的 TTL 接管逻辑。
    env.desktop_db.connection().unwrap().execute(
        "UPDATE orchestration_leases SET heartbeat_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-1 minute') WHERE name = 'orchestration'",
        [],
    ).unwrap();
    let AcquireOutcome::Acquired(grant) = desktop.acquire().unwrap() else {
        panic!("an expired term must yield to the desktop");
    };
    assert_eq!(grant.fence.epoch, epoch + 1);
    assert!(grant.took_over_expired);
    assert!(!grant.allows_exclusive_startup());
    drop(rebound);
    assert!(desktop.release_fence(&grant.fence, true).unwrap());
    drop(release);
    never_hosts_within(&mut running.status, Duration::from_millis(500)).await;
    assert_eq!(running.status.borrow().phase, HostPhase::Wedged);
    running.shutdown.send(true).expect("supervisor alive");
    tokio::time::timeout(WAIT, running.task)
        .await
        .expect("shutdown")
        .expect("supervisor");
}
