//! daemon 作为编排宿主的骨架（docs/123 route B，S8a）。
//!
//! 「编排宿主」= 持有 W1 租约 + 监听固定端口并发布 manifest + 编排表的唯一写者，三者
//! 同属一个进程（§1.3）。S8a 让 daemon 能完整地取得、持有、交出前两样；S8b-1 起任期里
//! serve 真实的工具面（crate 的 `build_router`，[`surface`]），只读的工具与路由在本地执行，
//! 桌面工具通过 control 通道转发，启动与工作流由本任期负责。
//!
//! 开关（§8 S8 行）：
//! - `--orchestrator-host`：允许当宿主；没有它 daemon 永不打开 data.db、不碰租约和端口。
//! - `--orchestrator-port` / `--orchestrator-bind-mode`：由桌面显式传入（§3.2 第 2 条）。
//! - `CC_PANES_DAEMON_ORCHESTRATOR=0`：硬关。
//! - 设置 `orchestrator.host = desktop|auto`（默认 `desktop`），环境变量
//!   `CC_PANES_ORCHESTRATOR_HOST` 覆盖；`desktop` 时不申请，正在当宿主就让出。
//!
//! 时序（§3.3）：**租约 → 端口 → manifest**；交出时 **停接新的 → 排空 → 关监听 →
//! 退役 manifest → 释放租约**。只有排空成功、且本任期拿到的租约本身是 clean 交接来的，
//! 才以 clean 释放（否则会把上一任没恢复的在途工作「洗白」）。

mod acp;
mod automations;
mod background;
mod bots;
mod bridge_proxy;
pub mod db;
pub mod election;
pub(crate) mod exit_writer;
mod forwarding;
pub mod gate;
pub(crate) mod heavy;
pub mod host_ports;
mod im;
mod launch;
pub mod link;
pub mod listener;
pub mod manifest;
pub(crate) mod notices;
pub mod policy;
mod queue;
pub mod routes;
pub mod supervisor;
pub mod surface;

#[cfg(test)]
mod supervisor_tests;
#[cfg(test)]
mod surface_tests;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cc_panes_core::models::orchestrator_settings::OrchestratorHostMode;
use cc_panes_core::services::{DaemonOrchestratorStatus, SettingsService, WorkspaceService};
use cc_panes_core::utils::orchestrator_bind;
use parking_lot::Mutex;
use tokio::sync::{oneshot, watch};
use tracing::{error, info, warn};

use crate::orchestrator_control::OrchestratorControl;
use election::Ineligible;
use gate::InflightGate;
pub use supervisor::Supervisor;
pub use surface::HostSeed;

/// 硬关开关（daemon 侧）。
pub const DAEMON_ORCHESTRATOR_ENV: &str = "CC_PANES_DAEMON_ORCHESTRATOR";

/// `--orchestrator-bind-mode`，取值与设置 `orchestrator.bindMode` 相同。
#[derive(clap::ValueEnum, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BindMode {
    #[default]
    Auto,
    Loopback,
    All,
}

impl BindMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Loopback => "loopback",
            Self::All => "all",
        }
    }
}

/// daemon 命令行里与宿主有关的参数。
#[derive(clap::Args, Debug, Clone, Default)]
pub struct HostArgs {
    /// Allow this daemon to become the orchestration host (route B, docs/123 §3.2).
    #[arg(long = "orchestrator-host", default_value_t = false)]
    pub orchestrator_host: bool,

    /// Fixed orchestrator port, passed in by the desktop (never derived from this binary's build type).
    #[arg(long = "orchestrator-port", value_parser = clap::value_parser!(u16).range(1..))]
    pub orchestrator_port: Option<u16>,

    /// Listen address policy for the orchestrator port: auto | loopback | all.
    #[arg(long = "orchestrator-bind-mode", value_enum, default_value_t = BindMode::Auto)]
    pub orchestrator_bind_mode: BindMode,
}

/// `CC_PANES_DAEMON_ORCHESTRATOR` 的取值是否为硬关。
pub fn hard_off(raw: Option<&str>) -> bool {
    raw.map(|value| value.trim().to_ascii_lowercase())
        .is_some_and(|value| matches!(value.as_str(), "0" | "false" | "off" | "no"))
}

/// 进程生命周期内不变的那部分配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostLaunch {
    pub requested: bool,
    pub port: Option<u16>,
    pub bind_mode: BindMode,
    pub hard_off: bool,
    pub under_wsl: bool,
}

impl HostLaunch {
    pub fn from_args(args: &HostArgs, daemon_env: Option<&str>, under_wsl: bool) -> Self {
        Self {
            requested: args.orchestrator_host,
            port: args.orchestrator_port,
            bind_mode: args.orchestrator_bind_mode,
            hard_off: hard_off(daemon_env),
            under_wsl,
        }
    }

    /// 不会随运行改变的不合格原因；有就根本不起 supervisor。优先级：硬关 > 没要求 > WSL > 没端口。
    pub fn static_ineligibility(&self) -> Option<Ineligible> {
        if self.hard_off {
            Some(Ineligible::HardOff)
        } else if !self.requested {
            Some(Ineligible::NotRequested)
        } else if self.under_wsl {
            Some(Ineligible::UnderWsl)
        } else if self.port.is_none() {
            Some(Ineligible::NoPort)
        } else {
            None
        }
    }
}

/// 节奏与上限。生产值见 [`HostTimings::production`]；测试用短值。
#[derive(Debug, Clone)]
pub struct HostTimings {
    /// 不当宿主时重判、当宿主时自检的周期。
    pub poll: Duration,
    /// `kind=desktop` 连接多久不 hello 就算旧桌面（§3.4 的 T）。
    pub hello_timeout: Duration,
    /// 绑定重试间隔（§3.2 第 4 条：1/2/4/8 秒，共 5 次）。
    pub bind_retry_delays: Vec<Duration>,
    /// 绑定 5 次都失败后，多久再参加选举。
    pub after_bind_failure: Duration,
    /// 排空上限：`CREATE_LAUNCH_DEADLINE`（50 秒）加余量（§3.3 第 3 步）。
    pub drain_deadline: Duration,
    /// axum graceful 关监听的上限，超时 abort。
    pub listener_stop: Duration,
    /// 停心跳 + 释放的上限。
    pub release_wait: Duration,
    /// 租约心跳周期。
    pub heartbeat: Duration,
    /// 交接请求的保持期：期间不再申请，留给请求方去拿租约。
    pub handover_hold: Duration,
    /// 任期 runtime 关掉之后，等还在跑的阻塞工作结束的上限；过了就当卡住，本进程不再当
    /// 宿主（`surface::TERM_WORK_DEADLINE`，§8.4d）。
    pub term_work_deadline: Duration,
}

impl HostTimings {
    pub fn production() -> Self {
        Self {
            poll: Duration::from_secs(1),
            hello_timeout: Duration::from_secs(5),
            bind_retry_delays: [1, 2, 4, 8].map(Duration::from_secs).to_vec(),
            after_bind_failure: Duration::from_secs(30),
            drain_deadline: Duration::from_secs(60),
            listener_stop: Duration::from_secs(5),
            release_wait: Duration::from_secs(7),
            heartbeat: cc_panes_core::models::orchestration_lease::LEASE_HEARTBEAT_INTERVAL,
            handover_hold: Duration::from_secs(30),
            term_work_deadline: surface::TERM_WORK_DEADLINE,
        }
    }
}

pub type HostModeSource = Arc<dyn Fn() -> OrchestratorHostMode + Send + Sync>;
pub type ForeignProbe = Arc<dyn Fn(u16, &std::path::Path) -> bool + Send + Sync>;
pub type BindHostResolver = Arc<dyn Fn(BindMode, &db::HostDb) -> String + Send + Sync>;

/// supervisor 的全部依赖。
pub struct HostContext {
    pub launch: HostLaunch,
    pub timings: HostTimings,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub host_mode: HostModeSource,
    pub control: Arc<OrchestratorControl>,
    pub gate: Arc<InflightGate>,
    pub probe: ForeignProbe,
    pub bind_host: BindHostResolver,
    pub pid: u32,
    /// 测试在任期的两个窗口里插入动作（例如接管租约）；生产为空。
    pub hooks: TermHooks,
    /// 任期工具面用到的进程级对象（S8b-1）。只在任期里使用；默认 `desktop` 下不碰。
    pub seed: Arc<HostSeed>,
}

#[cfg(test)]
type ServingHook = Arc<dyn Fn(&tokio::runtime::Handle) + Send + Sync>;

/// 任期里两个容易漏核对的窗口：端口绑上之后、发布 manifest 之前；发布之后、开门之前。
#[derive(Default, Clone)]
pub struct TermHooks {
    pub after_bind: Option<Arc<dyn Fn() + Send + Sync>>,
    pub after_publish: Option<Arc<dyn Fn() + Send + Sync>>,
    /// 开始 serve 之后，拿到本任期 runtime 的句柄（测试在上面放一个卡住的阻塞读）。
    #[cfg(test)]
    pub while_serving: Option<ServingHook>,
}

/// 生产用的开关来源：最多每 2 秒重读一次 config.toml，再套环境变量覆盖。重读失败时
/// **不沿用**内存里之前的 `auto`（见 [`host_mode_after_reload`]）。
fn settings_host_mode(settings: Arc<SettingsService>) -> HostModeSource {
    let state: Mutex<(Option<Instant>, OrchestratorHostMode)> =
        Mutex::new((None, OrchestratorHostMode::Desktop));
    Arc::new(move || {
        let mut state = state.lock();
        if state
            .0
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(2))
        {
            let reloaded = settings.reload_from_disk();
            if let Err(error) = &reloaded {
                warn!(%error, "[orchestrator-host] settings reload failed; not hosting until it reads again");
            }
            let file_exists = settings.config_path().is_file();
            let env =
                std::env::var(cc_panes_core::models::orchestrator_settings::ORCHESTRATOR_HOST_ENV)
                    .ok();
            state.1 = host_mode_after_reload(
                reloaded.is_ok(),
                file_exists,
                &settings.get_settings().orchestrator,
                env.as_deref(),
            );
            state.0 = Some(Instant::now());
        }
        state.1
    })
}

/// 重读之后的开关：
/// - 读到了 → 设置 + 环境变量覆盖；
/// - 文件不存在 → 按默认设置（`desktop`）+ 环境变量覆盖（全新数据目录也能用环境变量开）；
/// - 文件在但读不了 / 解析失败 → `desktop`：内存里残留的 `auto` 不能让 daemon 继续当宿主。
fn host_mode_after_reload(
    reloaded: bool,
    file_exists: bool,
    current: &cc_panes_core::models::orchestrator_settings::OrchestratorSettings,
    env: Option<&str>,
) -> OrchestratorHostMode {
    if reloaded {
        current.host_mode_with_env(env)
    } else if !file_exists {
        cc_panes_core::models::orchestrator_settings::OrchestratorSettings::default()
            .host_mode_with_env(env)
    } else {
        OrchestratorHostMode::Desktop
    }
}

/// 生产用的绑定地址：`auto` 按工作空间 + launch history 的 WSL 信号决定（§3.2 第 3 条，
/// 与桌面同一个 `decide_bind`），拿不到信号时 fail-open 到 `0.0.0.0`。
fn production_bind_host(workspaces: Arc<WorkspaceService>) -> BindHostResolver {
    Arc::new(move |mode, db| {
        let signal = (mode == BindMode::Auto).then(|| {
            let listed = workspaces.list_workspaces()?;
            if let Some(signal) = orchestrator_bind::workspace_wsl_signal(&listed) {
                return Ok(Some(signal));
            }
            Ok(db
                .wsl_launch_history()?
                .then(|| "launch history".to_string()))
        });
        let decision = orchestrator_bind::decide_bind(
            mode.as_str(),
            signal,
            orchestrator_bind::wsl_networking_mirrored(),
        );
        info!(host = %decision.host, reason = %decision.reason, "[orchestrator-host] bind decision");
        decision.host
    })
}

/// 跑在独立 runtime（Q1：编排与 PTY 同进程、不同 runtime）上的宿主 supervisor。
pub struct HostHandle {
    done: oneshot::Receiver<()>,
}

impl HostHandle {
    /// daemon 关停：supervisor 已收到同一个关停信号，在这里等它排空、退役、释放完。
    pub async fn join(self, bound: Duration) {
        if tokio::time::timeout(bound, self.done).await.is_err() {
            warn!(
                "[orchestrator-host] host did not finish its handover before the daemon exit bound"
            );
        }
    }
}

/// 生产入口。静态不合格时只记状态、不起线程（默认 `desktop` 下的 daemon 从不被传
/// `--orchestrator-host`，走的就是这条）。
pub fn start(
    launch: HostLaunch,
    data_dir: PathBuf,
    db_path: PathBuf,
    seed: Arc<HostSeed>,
    control: Arc<OrchestratorControl>,
    shutdown: watch::Receiver<bool>,
) -> Option<HostHandle> {
    if let Some(reason) = launch.static_ineligibility() {
        control
            .host_link()
            .set_detail(DaemonOrchestratorStatus::disabled(&reason.code()));
        info!(reason = %reason.code(), "[orchestrator-host] orchestration hosting disabled");
        return None;
    }
    // Allocate a single gate for this daemon generation even if the desktop
    // wins the first term. The desktop then proxies to this same allocator.
    if seed
        .settings
        .get_settings()
        .orchestrator
        .background
        .effective()
        .heavy_jobs
        && !seed.settings.get_settings().orchestrator.desktop_is_host()
    {
        control.heavy.get_or_init(|| heavy::DaemonGate::new(&seed));
    }
    let ctx = Arc::new(HostContext {
        launch,
        timings: HostTimings::production(),
        data_dir: data_dir.clone(),
        db_path,
        host_mode: settings_host_mode(seed.settings.clone()),
        control,
        gate: InflightGate::new(),
        probe: Arc::new(|port, dir| {
            cc_panes_core::services::terminal_service::local_orchestrator_endpoint_reachable(
                port, dir,
            )
        }),
        bind_host: production_bind_host(seed.workspace_service.clone()),
        pid: std::process::id(),
        hooks: TermHooks::default(),
        seed,
    });
    let supervisor = Supervisor::new(ctx);
    let (done_tx, done) = oneshot::channel();
    let spawned = std::thread::Builder::new()
        .name("cc-panes-orchestrator-host".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("cc-panes-orchestrator-host")
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    error!(%error, "[orchestrator-host] cannot create the host runtime");
                    return;
                }
            };
            runtime.block_on(supervisor.run(shutdown));
            let _ = done_tx.send(());
        });
    if let Err(error) = spawned {
        error!(%error, "[orchestrator-host] cannot start the host thread");
        return None;
    }
    Some(HostHandle { done })
}

#[cfg(test)]
mod switch_tests {
    use super::*;
    use cc_panes_core::models::orchestrator_settings::OrchestratorSettings;

    fn auto() -> OrchestratorSettings {
        OrchestratorSettings {
            host: "auto".to_string(),
            ..OrchestratorSettings::default()
        }
    }

    #[test]
    fn a_failed_reload_never_keeps_a_previous_auto() {
        use OrchestratorHostMode::{Auto, Desktop};
        assert_eq!(host_mode_after_reload(true, true, &auto(), None), Auto);
        assert_eq!(
            host_mode_after_reload(true, true, &auto(), Some("desktop")),
            Desktop
        );
        // 文件在但读不了 / 解析失败：内存里的 auto（上次读到的）不算数，环境变量也不救。
        assert_eq!(host_mode_after_reload(false, true, &auto(), None), Desktop);
        assert_eq!(
            host_mode_after_reload(false, true, &auto(), Some("auto")),
            Desktop
        );
        // 文件不存在：按默认设置（desktop），环境变量可以显式打开。
        assert_eq!(host_mode_after_reload(false, false, &auto(), None), Desktop);
        assert_eq!(
            host_mode_after_reload(false, false, &auto(), Some("auto")),
            Auto
        );
    }

    /// 真实 `SettingsService`：内存里是 `auto`，磁盘上的文件坏了 → 开关读成 `desktop`。
    #[test]
    fn a_corrupt_config_file_turns_hosting_off() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let settings = Arc::new(SettingsService::new_with_config_path(path.clone()));
        let mut current = settings.get_settings();
        current.orchestrator.host = "auto".to_string();
        settings
            .replace_settings_verbatim(current)
            .expect("save auto");
        std::fs::write(&path, "this is [not toml").expect("corrupt");
        assert_eq!(settings.get_settings().orchestrator.host, "auto");
        let mode = settings_host_mode(settings.clone());
        assert_eq!(mode(), OrchestratorHostMode::Desktop);
    }
}
