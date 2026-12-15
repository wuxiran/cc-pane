//! 宿主 supervisor：选举 → 任期（租约 → 端口 → manifest → 心跳）→ 让出 / 关停（停接新的 →
//! 排空 → 关监听 → 退役 → 释放）→ 回到选举。docs/123 §3.3。
//!
//! **从不出现两个宿主**靠的是租约：判定为 `Contend` 之后仍要 `acquire` 成功；拿不到就不绑端口。
//! 当宿主期间每个周期核对一次 fence：被接管（或查不清）就立即停止服务（不排空：别人已经是
//! 宿主，本任期的写入已被 fence 挡掉）。

use std::sync::Arc;
use std::time::{Duration, Instant};

use cc_panes_api::control::{HostRole, OrchestratorHostState};
use cc_panes_core::models::orchestration_lease::{
    AcquireOutcome, LeaseFence, LeaseGrant, LeaseOwner, LeaseOwnerKind, ORCHESTRATOR_PROTOCOL,
};
use cc_panes_core::models::orchestrator_settings::OrchestratorHostMode;
use cc_panes_core::services::{DaemonOrchestratorStatus, LeaseService, TermHeartbeat};
use tokio::sync::watch;
use tracing::{error, info, warn};

use super::db::HostDb;
use super::election::{decide, ElectionInputs, Ineligible, StandReason, Verdict};
use super::listener::{self, ServeHandle};
use super::manifest::{self, HostIdentity};
use super::surface::{TermIdentity, TermSurface, TermTeardown, LOST_TERM_DRAIN};
use super::HostContext;

/// supervisor 此刻在做什么（测试与日志用；`/api/daemon/status` 用它的投影）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostPhase {
    Starting,
    Standby(String),
    Acquiring,
    Binding {
        attempt: u32,
    },
    BindFailed,
    Hosting {
        epoch: i64,
        port: u16,
        started_at: u64,
    },
    Draining {
        epoch: i64,
    },
    /// 一个任期的工作在上限内没结束（§8.4d）：租约没释放、留给 TTL，本进程永不再当宿主；
    /// daemon 照常服务终端。
    Wedged,
    Stopped,
}

impl HostPhase {
    fn code(&self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Standby(_) => "standby",
            Self::Acquiring => "acquiring",
            Self::Binding { .. } => "binding",
            Self::BindFailed => "bindFailed",
            Self::Hosting { .. } => "hosting",
            Self::Draining { .. } => "draining",
            Self::Wedged => "wedged",
            Self::Stopped => "stopped",
        }
    }
}

/// 一个任期为什么结束。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEnding {
    /// daemon 关停。
    Shutdown,
    /// 选举判定让出（原因码）。
    Yielded(String),
    /// 租约被接管或查不清：立即停服务，不排空。
    LeaseLost,
    /// 5 次都绑不上端口。
    BindFailed,
    /// 编排监听自己停了。
    ListenerDied,
    /// manifest 写不进去。
    ManifestFailed,
    /// 任期工具面组装不起来（S8b-1）：不发布、不 serve，按拿到时的状态释放。
    SurfaceFailed,
}

/// 释放租约的结局。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Release {
    Clean,
    Unclean,
    /// 释放时租约已不是我们的。
    NotOwned,
    /// 任期工作卡住（§8.4d）：心跳已停、**不释放**，租约留给 TTL 过期，下一任按不干净接管。
    Abandoned,
    Failed(String),
}

/// 一个结束了的任期（申请到租约才算任期）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermReport {
    pub epoch: i64,
    pub port: Option<u16>,
    /// 租约是 clean 交接来的（`allows_exclusive_startup`）。
    pub inherited_clean: bool,
    pub ending: TermEnding,
    /// 在途工作在上限内清零了。
    pub drained: bool,
    pub release: Release,
}

/// supervisor 对外的快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSnapshot {
    pub phase: HostPhase,
    /// 已结束的任期，按时间顺序。
    pub terms: Vec<TermReport>,
    /// 申请时租约在别人手里的次数（选举判定可以申请，但租约裁决为否）。
    pub lease_refusals: u32,
    pub eligible: bool,
}

pub struct Supervisor {
    ctx: Arc<HostContext>,
    status: watch::Sender<HostSnapshot>,
}

/// 任期外的循环每轮之后做什么。
enum Next {
    Continue,
    Cooldown(Duration),
    /// 本进程永不再参选（§8.4d）：只等 daemon 关停。
    Wedged,
    Stop,
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl Supervisor {
    pub fn new(ctx: Arc<HostContext>) -> Self {
        ctx.control.host_link().observe_gate(&ctx.gate);
        let (status, _) = watch::channel(HostSnapshot {
            phase: HostPhase::Starting,
            terms: Vec::new(),
            lease_refusals: 0,
            eligible: false,
        });
        // 在 supervisor 线程第一次判定之前就报「启动中」：桌面不能把初始的 `disabled`
        // 误读成「daemon 不会当宿主」而抢先申请。
        ctx.control
            .host_link()
            .set_detail(DaemonOrchestratorStatus {
                enabled: true,
                phase: HostPhase::Starting.code().to_string(),
                ..DaemonOrchestratorStatus::default()
            });
        Self { ctx, status }
    }

    #[cfg(test)]
    pub fn subscribe(&self) -> watch::Receiver<HostSnapshot> {
        self.status.subscribe()
    }

    fn set_phase(&self, phase: HostPhase) {
        let inflight = u32::try_from(self.ctx.gate.inflight()).unwrap_or(u32::MAX);
        self.status
            .send_modify(|snapshot| snapshot.phase = phase.clone());
        let snapshot = self.status.borrow().clone();
        let (host, lease_epoch, port, reason) = match &phase {
            HostPhase::Hosting { epoch, port, .. } => (true, Some(*epoch), Some(*port), None),
            HostPhase::Draining { epoch } => (true, Some(*epoch), None, None),
            HostPhase::Standby(reason) => (false, None, None, Some(reason.clone())),
            _ => (false, None, None, None),
        };
        self.ctx
            .control
            .host_link()
            .set_detail(DaemonOrchestratorStatus {
                enabled: true,
                eligible: snapshot.eligible,
                host,
                phase: phase.code().to_string(),
                reason,
                lease_epoch,
                port,
                inflight_launches: inflight,
            });
    }

    fn set_eligible(&self, eligible: bool) {
        self.status.send_if_modified(|snapshot| {
            std::mem::replace(&mut snapshot.eligible, eligible) != eligible
        });
    }

    fn set_host_state(
        &self,
        role: HostRole,
        epoch: Option<i64>,
        port: Option<u16>,
        lifecycle: &str,
    ) {
        self.ctx.control.set_host_state(OrchestratorHostState {
            role,
            epoch: epoch.and_then(|epoch| u64::try_from(epoch).ok()),
            port,
            lifecycle: lifecycle.to_string(),
        });
    }

    /// 跑到 `shutdown` 为 true（或发送端被丢弃）为止；正在当宿主就先按 §3.3 交出。
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let mut changes = self.ctx.control.host_link().subscribe();
        let mut db: Option<HostDb> = None;
        info!(
            port = ?self.ctx.launch.port,
            bind_mode = self.ctx.launch.bind_mode.as_str(),
            "[orchestrator-host] supervisor started"
        );
        loop {
            if *shutdown.borrow() {
                break;
            }
            let next = self.elect(&mut db, &mut shutdown, &mut changes).await;
            match next {
                Next::Continue => {}
                Next::Stop => break,
                Next::Wedged => {
                    // 不再选举、不再打开库；状态一直报 wedged，直到 daemon 关停。
                    while !*shutdown.borrow() {
                        if shutdown.changed().await.is_err() {
                            break;
                        }
                    }
                    break;
                }
                Next::Cooldown(delay) => {
                    if !wait_event(
                        &mut shutdown,
                        &mut changes,
                        Some(Instant::now() + delay),
                        delay,
                    )
                    .await
                    {
                        break;
                    }
                }
            }
        }
        if self.status.borrow().phase == HostPhase::Wedged {
            // 不改成 stopped：状态要一直报「卡住、不再参选」，直到进程退出。
            self.set_host_state(HostRole::Vacant, None, None, "wedged");
            info!("[orchestrator-host] supervisor stopped; this process never hosts again");
            return;
        }
        self.set_host_state(HostRole::Vacant, None, None, "stopped");
        self.set_phase(HostPhase::Stopped);
        info!("[orchestrator-host] supervisor stopped");
    }

    /// 运行期资格：开关 → follower → 窗口。开关为 `desktop` 时**不打开** data.db。
    async fn eligibility(&self, db: &mut Option<HostDb>) -> Result<HostDb, Ineligible> {
        if (self.ctx.host_mode)() != OrchestratorHostMode::Auto {
            *db = None;
            return Err(Ineligible::SwitchDesktop);
        }
        let current = match db.clone() {
            Some(current) => current,
            None => {
                let path = self.ctx.db_path.clone();
                let opened = blocking(move || HostDb::open(&path))
                    .await
                    .unwrap_or_else(|error| Err(Ineligible::Database(error)))?;
                *db = Some(opened.clone());
                opened
            }
        };
        let checking = current.clone();
        blocking(move || checking.writable_in_window())
            .await
            .unwrap_or_else(|error| Err(Ineligible::NotWritable(error)))?;
        Ok(current)
    }

    async fn inputs(
        &self,
        eligibility: Result<(), Ineligible>,
        hosting: bool,
    ) -> (ElectionInputs, Option<Instant>) {
        let now = Instant::now();
        let link = self.ctx.control.host_link();
        let (desktops, next_deadline) = link.desktops(now, self.ctx.timings.hello_timeout);
        let handover_requested = link.handover_pending(now, self.ctx.timings.handover_hold);
        let mut inputs = ElectionInputs {
            eligibility,
            desktops,
            own_protocol: u32::try_from(ORCHESTRATOR_PROTOCOL).unwrap_or(u32::MAX),
            foreign_host: false,
            handover_requested,
            hosting,
        };
        // 只有其余条件都允许申请时才去探别人的 manifest（要发一个 HTTP 请求）。
        if !hosting && decide(&inputs) == Verdict::Contend {
            let data_dir = self.ctx.data_dir.clone();
            let probe = self.ctx.probe.clone();
            let pid = self.ctx.pid;
            inputs.foreign_host =
                blocking(move || manifest::foreign_host_live(&data_dir, pid, &*probe))
                    .await
                    .unwrap_or(false);
        }
        (inputs, next_deadline)
    }

    async fn elect(
        &self,
        db: &mut Option<HostDb>,
        shutdown: &mut watch::Receiver<bool>,
        changes: &mut watch::Receiver<u64>,
    ) -> Next {
        let eligibility = self.eligibility(db).await;
        self.set_eligible(eligibility.is_ok());
        let current_db = eligibility.as_ref().ok().cloned();
        let (inputs, next_deadline) = self.inputs(eligibility.map(|_| ()), false).await;
        match decide(&inputs) {
            Verdict::Stand(reason) => {
                let code = reason.code();
                if self.status.borrow().phase != HostPhase::Standby(code.clone()) {
                    info!(reason = %code, "[orchestrator-host] not hosting");
                }
                self.set_phase(HostPhase::Standby(code));
                if wait_event(shutdown, changes, next_deadline, self.ctx.timings.poll).await {
                    Next::Continue
                } else {
                    Next::Stop
                }
            }
            Verdict::Contend => {
                let Some(current_db) = current_db else {
                    return Next::Continue;
                };
                match self.term(current_db, db, shutdown, changes).await {
                    None => Next::Cooldown(self.ctx.timings.poll),
                    Some(report) if report.release == Release::Abandoned => {
                        // 本进程永不再参选（§8.4d）：卡住的线程还拿着这份库。
                        self.set_eligible(false);
                        self.set_phase(HostPhase::Wedged);
                        self.status
                            .send_modify(|snapshot| snapshot.terms.push(report));
                        Next::Wedged
                    }
                    Some(report) => {
                        let ending = report.ending.clone();
                        // 任期已结束：状态立刻离开 hosting / draining（桌面据此判断）。
                        if ending != TermEnding::BindFailed {
                            self.set_phase(HostPhase::Standby("cooldown".to_string()));
                        }
                        self.status
                            .send_modify(|snapshot| snapshot.terms.push(report));
                        match ending {
                            TermEnding::Shutdown => Next::Stop,
                            TermEnding::BindFailed => {
                                Next::Cooldown(self.ctx.timings.after_bind_failure)
                            }
                            _ => Next::Cooldown(self.ctx.timings.poll),
                        }
                    }
                }
            }
        }
    }

    /// 一个任期。`None` = 没拿到租约（不算任期）。
    async fn term(
        &self,
        db: HostDb,
        cached_db: &mut Option<HostDb>,
        shutdown: &mut watch::Receiver<bool>,
        changes: &mut watch::Receiver<u64>,
    ) -> Option<TermReport> {
        let timings = &self.ctx.timings;
        self.set_phase(HostPhase::Acquiring);
        let identity = HostIdentity {
            pid: self.ctx.pid,
            started_at: now_millis(),
        };
        let owner = LeaseOwner {
            // 每个任期一个持有者身份：上一任期的 fence 永远不会在下一任期复活。
            id: format!("daemon-{}-{}", identity.pid, identity.started_at),
            kind: LeaseOwnerKind::Daemon,
            pid: identity.pid,
            started_at: i64::try_from(identity.started_at).unwrap_or(i64::MAX),
            protocol: ORCHESTRATOR_PROTOCOL,
        };
        let service = Arc::new(db.lease_service(owner));
        let acquiring = service.clone();
        let grant: LeaseGrant = match blocking(move || acquiring.acquire()).await {
            Ok(Ok(AcquireOutcome::Acquired(grant))) => grant,
            Ok(Ok(AcquireOutcome::HeldByOther(row))) => {
                info!(holder = ?row.owner_id, kind = ?row.owner_kind, epoch = row.epoch,
                    "[orchestrator-host] lease is held elsewhere; not hosting");
                self.status
                    .send_modify(|snapshot| snapshot.lease_refusals += 1);
                return None;
            }
            Ok(Err(error)) => {
                warn!(%error, "[orchestrator-host] lease acquire failed");
                // follower 可能已不可用（窗口、锁中毒）：下一轮重新打开。
                *cached_db = None;
                return None;
            }
            Err(error) => {
                warn!(%error, "[orchestrator-host] lease acquire task failed");
                return None;
            }
        };
        let epoch = grant.fence.epoch;
        let inherited_clean = grant.allows_exclusive_startup();
        info!(
            epoch,
            inherited_clean,
            took_over_expired = grant.took_over_expired,
            "[orchestrator-host] orchestration lease acquired"
        );
        // 从这里起本任期持有租约：正常结束时释放，工作卡住则让租约过期。只续这一个 fence（不重新申请）：
        // 任何一次续租失败本任期就结束，释放也只针对这个 fence（§5.2）。
        let heartbeat =
            TermHeartbeat::spawn(service.clone(), grant.fence.clone(), timings.heartbeat);
        let mut lost = heartbeat.lost();
        let fence = grant.fence.clone();
        let mut report = TermReport {
            epoch,
            port: None,
            inherited_clean,
            ending: TermEnding::Shutdown,
            drained: true,
            release: Release::NotOwned,
        };

        // 端口（§3.2 第 4 条：1/2/4/8 秒重试，5 次）。
        let port = self.ctx.launch.port.unwrap_or(0);
        let resolve_db = db.clone();
        let resolver = self.ctx.bind_host.clone();
        let mode = self.ctx.launch.bind_mode;
        let bind_host = blocking(move || resolver(mode, &resolve_db))
            .await
            .unwrap_or_else(|_| "0.0.0.0".to_string());
        let mut attempt = 0_u32;
        let bound = loop {
            if let Err(ending) = self.recheck(&db, &service, &fence).await {
                return Some(self.end_unserved(report, heartbeat, ending, None).await);
            }
            attempt += 1;
            self.set_phase(HostPhase::Binding { attempt });
            match listener::bind(&bind_host, port) {
                Ok(bound) => break Some(bound),
                Err(message) => {
                    warn!(attempt, %message, "[orchestrator-host] bind attempt failed");
                    let Some(delay) = timings.bind_retry_delays.get(attempt as usize - 1).copied()
                    else {
                        break None;
                    };
                    // 退避期间：关停、租约丢失立即结束；连接 / 交接 / 开关变化立即重判。
                    if let Err(ending) = self
                        .backoff(&db, &service, &fence, delay, shutdown, changes, &mut lost)
                        .await
                    {
                        return Some(self.end_unserved(report, heartbeat, ending, None).await);
                    }
                }
            }
        };
        let Some(bound) = bound else {
            self.set_phase(HostPhase::BindFailed);
            // 没服务过任何请求：交出去的状态就是拿到时的状态。
            return Some(
                self.end_unserved(report, heartbeat, TermEnding::BindFailed, None)
                    .await,
            );
        };

        // manifest（§3.5）：先写 manifest，再 serve。写之前、开门之前各对数据库核对一次 fence
        // 与资格：拿不准就不发布、不接请求。
        let data_dir = self.ctx.data_dir.clone();
        let token = {
            let data_dir = data_dir.clone();
            blocking(move || manifest::session_token(&data_dir))
                .await
                .unwrap_or_else(|_| manifest::generate_token())
        };
        let actual_port = bound.local_addr().map(|addr| addr.port()).unwrap_or(port);
        report.port = Some(actual_port);
        // 任期工具面（§8.4.3 第 4 步）：桥 token 先生成好，同时交给工具面和 manifest。在发布
        // **之前**组装：组装不起来就不发布、不 serve（S8b-1 记录，§8.4d）。
        let bridge_token = manifest::generate_token();
        let term_seed = self.ctx.seed.for_current_term();
        let mcp_owner = crate::shared_mcp_owner::active(&term_seed.daemon);
        let surface = {
            let seed = term_seed.clone();
            let surface_db = db.clone();
            let gate = self.ctx.gate.clone();
            let term_identity = TermIdentity {
                token: token.clone(),
                bridge_token: bridge_token.clone(),
                started_at: identity.started_at,
            };
            blocking(move || TermSurface::build(&seed, &surface_db, gate, term_identity))
                .await
                .and_then(|built| built)
        };
        let surface = match surface {
            Ok(surface) => surface,
            Err(error) => {
                warn!(%error, "[orchestrator-host] the term surface could not be built; not hosting");
                drop(bound);
                return Some(
                    self.end_unserved(report, heartbeat, TermEnding::SurfaceFailed, None)
                        .await,
                );
            }
        };
        if let Some(hook) = &self.ctx.hooks.after_bind {
            hook();
        }
        if let Err(ending) = self.recheck(&db, &service, &fence).await {
            drop(bound);
            return Some(
                self.end_unserved(report, heartbeat, ending, Some((surface, None)))
                    .await,
            );
        }
        let mut value = manifest::manifest_value(actual_port, &token, &bridge_token, identity);
        if surface.automations.is_some() {
            value[cc_panes_core::services::automation_service::AUTOMATION_HOST_FIELD] =
                serde_json::json!("daemon");
        }
        if term_seed.acp_enabled {
            value["daemonAcp"] = true.into();
        }
        value["daemonTaskQueue"] = true.into();
        let publish_dir = data_dir.clone();
        let published =
            blocking(move || manifest::publish(&publish_dir, value).map_err(|e| e.to_string()))
                .await
                .and_then(|result| result);
        if let Err(error) = published {
            warn!(%error, "[orchestrator-host] manifest publication failed");
            drop(bound);
            return Some(
                self.end_unserved(
                    report,
                    heartbeat,
                    TermEnding::ManifestFailed,
                    Some((surface, None)),
                )
                .await,
            );
        }
        if let Some(hook) = &self.ctx.hooks.after_publish {
            hook();
        }
        if let Err(ending) = self.recheck(&db, &service, &fence).await {
            drop(bound);
            return Some(
                self.end_unserved(report, heartbeat, ending, Some((surface, Some(identity))))
                    .await,
            );
        }
        let bindings = surface.state().task_binding_service.clone();
        if let Err(error) = bindings.writer().install(fence.clone()) {
            warn!(%error, "cannot activate orchestration writer");
            drop(bound);
            return Some(
                self.end_unserved(
                    report,
                    heartbeat,
                    TermEnding::SurfaceFailed,
                    Some((surface, Some(identity))),
                )
                .await,
            );
        }
        let exit_writer =
            super::exit_writer::ExitWriter::new(surface.handle(), self.ctx.gate.clone(), bindings);
        let exits = self
            .ctx
            .control
            .exits
            .get_or_init(|| super::exit_writer::ExitQueue::new(self.ctx.data_dir.clone()));
        *exits.writer.write() = Arc::downgrade(&exit_writer);
        let mut background = super::background::Background::start(&surface);
        self.ctx.gate.open();
        let driver = super::launch::Driver::start(
            &surface,
            service.clone(),
            inherited_clean,
            self.ctx.control.clone(),
            self.ctx.gate.clone(),
        );
        // 在本任期 runtime 上 serve 真实工具面（取代 S8a 的占位，§8.4.3 第 7 步）。
        let queue =
            super::queue::start(&surface, &term_seed, service.clone(), self.ctx.gate.clone());
        let offline_im = super::im::start(&surface, &term_seed, self.ctx.gate.clone());
        let serving = match ServeHandle::spawn_on(&surface.handle(), bound, surface.router()) {
            Ok(serving) => serving,
            Err(error) => {
                warn!(%error, "[orchestrator-host] listener could not start");
                self.ctx.gate.close();
                drop(queue);
                drop(offline_im);
                drop(background);
                driver.abort();
                report.inherited_clean = false;
                return Some(
                    self.end_unserved(
                        report,
                        heartbeat,
                        TermEnding::ListenerDied,
                        Some((surface, Some(identity))),
                    )
                    .await,
                );
            }
        };
        *self.ctx.control.host_link().rotation.write() = Some(Arc::new(super::routes::Rotation {
            service: service.clone(),
            fence: fence.clone(),
            identity,
            token: surface.state().token.clone(),
            gate: self.ctx.gate.clone(),
            data_dir: self.ctx.data_dir.clone(),
            serial: Default::default(),
        }));
        if let Some(automations) = &surface.automations {
            automations.activate(service.clone(), fence.clone());
        }
        self.set_host_state(HostRole::Daemon, Some(epoch), Some(actual_port), "ready");
        self.set_phase(HostPhase::Hosting {
            epoch,
            port: actual_port,
            started_at: identity.started_at,
        });
        info!(epoch, port = actual_port, bind_host = %bind_host, "[orchestrator-host] daemon is the orchestration host");
        #[cfg(test)]
        if let Some(hook) = &self.ctx.hooks.while_serving {
            hook(&surface.handle());
        }

        // 当宿主：续租失败立即结束；每个周期对数据库核对 fence 与选举。
        let ending = self
            .monitor(
                &db, &service, &fence, &serving, &term_seed, mcp_owner, shutdown, changes,
                &mut lost,
            )
            .await;
        drop(exit_writer);
        report.ending = ending.clone();
        self.ctx.gate.close();
        self.ctx.control.host_link().rotation.write().take();
        drop(queue);
        drop(offline_im);
        surface.cancel_commands();
        if ending == TermEnding::LeaseLost {
            // Another process holds the fence now: no further writes from this term.
            self.ctx.seed.detach_term_database();
            drop(background);
            // 别人已是宿主：不排空，立刻停服务；释放只会落空（不是我们的了）。工具面的
            // runtime 连同还开着的连接（MCP 流、长轮询）在 `LOST_TERM_DRAIN` 内收掉（§8.4.3）。
            driver.abort();
            serving
                .stop(timings.listener_stop.min(LOST_TERM_DRAIN))
                .await;
            report.drained = false;
        } else {
            // §3.3：停接新的 → 排空 → 关监听 → 退役 manifest → 释放。
            self.set_host_state(HostRole::Daemon, Some(epoch), Some(actual_port), "draining");
            self.set_phase(HostPhase::Draining { epoch });
            driver.cancel();
            let stopped = background.stop_tasks().await;
            report.drained = self.ctx.gate.drain(timings.drain_deadline).await && stopped;
            drop(background);
            driver.abort();
            if !report.drained {
                warn!(
                    inflight = self.ctx.gate.inflight(),
                    "[orchestrator-host] drain deadline passed; clean release is no longer possible"
                );
            }
            serving.stop(timings.listener_stop).await;
        }
        // 排空期间一直续租（排空上限 60 秒 > TTL 30 秒，在途请求还需要租约）；从这里起
        // 不再续：停心跳 → 退役 manifest → 有上限地等任期工作结束。
        if let TermTeardown::Stuck { live_threads } =
            self.tear_down(surface, &heartbeat, Some(identity)).await
        {
            return Some(self.wedge(report, ending, live_threads));
        }
        // 只有排空了、且拿到时就是 clean 的，才能告诉下一任「可以独占启动」。
        report.release = self
            .release(heartbeat, report.drained && inherited_clean)
            .await;
        self.set_host_state(HostRole::Vacant, None, None, "stopped");
        info!(epoch, ending = ?report.ending, release = ?report.release, drained = report.drained,
            "[orchestrator-host] hosting term ended");
        Some(report)
    }

    /// 拆任期工具面（§8.4d）：先停心跳（不再续租，但不释放）、立刻退役已发布的 manifest
    /// （都不碰任期工作的共享状态），再有上限地等任期工作结束。`Stuck` 时调用方走
    /// [`Self::wedge`]：不释放租约、本进程不再参选。
    async fn tear_down(
        &self,
        surface: TermSurface,
        heartbeat: &TermHeartbeat,
        published: Option<HostIdentity>,
    ) -> TermTeardown {
        heartbeat.stop_renewing();
        self.ctx.seed.detach_term_database();
        if let Some(identity) = published {
            self.retire(identity).await;
        }
        surface
            .shutdown(LOST_TERM_DRAIN, self.ctx.timings.term_work_deadline)
            .await
    }

    /// 任期工作在上限内没结束：租约**不**释放（心跳已停，留给 TTL 过期，下一任按不干净
    /// 接管，S4 / S8a 的路径），本进程永不再当宿主。不退出进程：daemon 拥有用户的 PTY 会话，
    /// 退出会杀掉所有终端（§8.4d）。卡住的线程最迟随进程退出回收。
    fn wedge(&self, mut report: TermReport, ending: TermEnding, live_threads: usize) -> TermReport {
        error!(
            epoch = report.epoch,
            live_threads,
            ending = ?ending,
            "[orchestrator-host] term work did not finish in time; the lease is left to expire \
             and this process will not host again"
        );
        report.ending = ending;
        report.drained = false;
        report.release = Release::Abandoned;
        self.set_host_state(HostRole::Vacant, None, None, "wedged");
        report
    }

    /// 还没开始服务就结束的任期：退役已发布的 manifest，按拿到时的状态释放
    /// （租约丢了就 unclean——只会落空）。
    async fn end_unserved(
        &self,
        mut report: TermReport,
        heartbeat: TermHeartbeat,
        ending: TermEnding,
        built: Option<(TermSurface, Option<HostIdentity>)>,
    ) -> TermReport {
        if ending == TermEnding::BindFailed {
            self.set_phase(HostPhase::BindFailed);
        }
        if let Some((surface, published)) = built {
            if let TermTeardown::Stuck { live_threads } =
                self.tear_down(surface, &heartbeat, published).await
            {
                return self.wedge(report, ending, live_threads);
            }
        }
        let clean = report.inherited_clean && ending != TermEnding::LeaseLost;
        report.drained = ending != TermEnding::LeaseLost;
        report.ending = ending;
        report.release = self.release(heartbeat, clean).await;
        info!(epoch = report.epoch, ending = ?report.ending, release = ?report.release,
            "[orchestrator-host] term ended before serving");
        report
    }

    /// 对**数据库**核对本任期的 fence，再核对资格与选举（当宿主的视角）。
    async fn recheck(
        &self,
        db: &HostDb,
        service: &Arc<LeaseService>,
        fence: &LeaseFence,
    ) -> Result<(), TermEnding> {
        let checking = service.clone();
        let captured = fence.clone();
        let holds = blocking(move || checking.holds_fence(&captured)).await;
        if !matches!(holds, Ok(Ok(true))) {
            warn!(epoch = fence.epoch, result = ?holds,
                "[orchestrator-host] lease no longer ours; stopping at once");
            return Err(TermEnding::LeaseLost);
        }
        let eligibility = if (self.ctx.host_mode)() != OrchestratorHostMode::Auto {
            Err(Ineligible::SwitchDesktop)
        } else {
            let checking = db.clone();
            blocking(move || checking.writable_in_window())
                .await
                .unwrap_or_else(|error| Err(Ineligible::NotWritable(error)))
        };
        self.set_eligible(eligibility.is_ok());
        let (inputs, _) = self.inputs(eligibility, true).await;
        if let Verdict::Stand(reason) = decide(&inputs) {
            info!(reason = %reason.code(), "[orchestrator-host] yielding the orchestration host");
            return Err(TermEnding::Yielded(stand_code(&reason)));
        }
        Ok(())
    }

    /// 绑定重试的退避：等满 `delay`；期间关停 / 续租失败立即结束，连接、hello、交接请求
    /// 变化立即重判（[`Self::recheck`]）。
    #[allow(clippy::too_many_arguments)]
    async fn backoff(
        &self,
        db: &HostDb,
        service: &Arc<LeaseService>,
        fence: &LeaseFence,
        delay: Duration,
        shutdown: &mut watch::Receiver<bool>,
        changes: &mut watch::Receiver<u64>,
        lost: &mut watch::Receiver<bool>,
    ) -> Result<(), TermEnding> {
        let until = tokio::time::Instant::now() + delay;
        loop {
            if *shutdown.borrow() {
                return Err(TermEnding::Shutdown);
            }
            if *lost.borrow() {
                return Err(TermEnding::LeaseLost);
            }
            tokio::select! {
                biased;
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return Err(TermEnding::Shutdown);
                    }
                }
                _ = lost.changed() => return Err(TermEnding::LeaseLost),
                _ = changes.changed() => self.recheck(db, service, fence).await?,
                _ = tokio::time::sleep_until(until) => return Ok(()),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn monitor(
        &self,
        db: &HostDb,
        service: &Arc<LeaseService>,
        fence: &LeaseFence,
        serving: &ServeHandle,
        term_seed: &super::surface::HostSeed,
        mcp_owner: bool,
        shutdown: &mut watch::Receiver<bool>,
        changes: &mut watch::Receiver<u64>,
        lost: &mut watch::Receiver<bool>,
    ) -> TermEnding {
        let mut next_deadline = None;
        loop {
            if *lost.borrow() {
                return TermEnding::LeaseLost;
            }
            let wake_at = {
                let periodic = Instant::now() + self.ctx.timings.poll;
                next_deadline.map_or(periodic, |deadline: Instant| deadline.min(periodic))
            };
            tokio::select! {
                biased;
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return TermEnding::Shutdown;
                    }
                }
                _ = lost.changed() => return TermEnding::LeaseLost,
                _ = changes.changed() => {}
                _ = tokio::time::sleep_until(tokio::time::Instant::from_std(wake_at)) => {}
            }
            if *shutdown.borrow() {
                return TermEnding::Shutdown;
            }
            if serving.is_finished() {
                return TermEnding::ListenerDied;
            }
            if let Err(ending) = self.recheck(db, service, fence).await {
                return ending;
            }
            if mcp_owner != crate::shared_mcp_owner::active(&term_seed.daemon)
                || !term_seed.same_routes(&self.ctx.seed.for_current_term())
            {
                return TermEnding::Yielded("backgroundSettingsChanged".into());
            }
            let now = Instant::now();
            next_deadline = self
                .ctx
                .control
                .host_link()
                .desktops(now, self.ctx.timings.hello_timeout)
                .1;
        }
    }

    async fn retire(&self, identity: HostIdentity) {
        let data_dir = self.ctx.data_dir.clone();
        match blocking(move || manifest::retire(&data_dir, identity).map_err(|e| e.to_string()))
            .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(error)) | Err(error) => {
                warn!(%error, "[orchestrator-host] could not retire the manifest")
            }
        }
    }

    /// 停心跳（等在途续租）再释放本任期的 fence，有上限。
    async fn release(&self, heartbeat: TermHeartbeat, clean: bool) -> Release {
        match tokio::time::timeout(
            self.ctx.timings.release_wait,
            heartbeat.stop_and_release(clean),
        )
        .await
        {
            Ok(Ok(true)) if clean => Release::Clean,
            Ok(Ok(true)) => Release::Unclean,
            Ok(Ok(false)) => Release::NotOwned,
            Ok(Err(error)) => Release::Failed(error.to_string()),
            Err(_) => Release::Failed("release timed out".to_string()),
        }
    }
}

fn stand_code(reason: &StandReason) -> String {
    reason.code()
}

/// 在阻塞线程池上跑（SQLite 最长等 busy_timeout、manifest 文件锁会 sleep）。
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| format!("blocking task failed: {error}"))
}

/// 等下一件事：关停、连接 / hello / 交接请求变化、某个桌面连接到了 hello 超时、或一个周期。
/// 返回 `false` = 该停了。
async fn wait_event(
    shutdown: &mut watch::Receiver<bool>,
    changes: &mut watch::Receiver<u64>,
    deadline: Option<Instant>,
    poll: Duration,
) -> bool {
    let wake_at = {
        let periodic = Instant::now() + poll;
        deadline.map_or(periodic, |deadline| deadline.min(periodic))
    };
    tokio::select! {
        biased;
        changed = shutdown.changed() => changed.is_ok() && !*shutdown.borrow(),
        _ = changes.changed() => !*shutdown.borrow(),
        _ = tokio::time::sleep_until(tokio::time::Instant::from_std(wake_at)) => !*shutdown.borrow(),
    }
}
