//! Orchestration host lease service (docs/123 §5.2, route B step S1).
//!
//! Wraps [`LeaseRepository`] with one owner identity and an injectable clock, and
//! keeps the current [`LeaseFence`] in memory for callers that need to fence SQL.
//! [`LeaseHeartbeat`] keeps the lease alive (re-acquiring when it was lost) on the
//! blocking pool, reports when its first acquire attempt has finished, and on
//! [`LeaseHeartbeat::stop_and_release`] waits for any in-flight database call
//! before releasing.
//!
//! The cached fence fails closed: any error or miss from acquire / heartbeat
//! drops it, so callers never keep fencing SQL with an epoch they cannot vouch for.
//!
//! S1 is behaviour-neutral: nothing is gated on holding the lease yet. The
//! `enforce` flag only changes how loudly losing it is logged (S4 / S8 will gate).

use crate::models::orchestration_lease::*;
use crate::repository::LeaseRepository;
use crate::utils::error::{AppError, AppResult};
use chrono::{DateTime, Utc};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

pub type LeaseClock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

/// Called by [`LeaseHeartbeat`] when a tick acquires the lease after not holding it
/// (docs/123 §8.4 S8b-4: wake the workflow driver instead of waiting for its safety tick).
pub type LeaseAcquiredHook = Arc<dyn Fn() + Send + Sync>;

/// What one heartbeat tick did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseTick {
    /// Holding; heartbeat written.
    Renewed(LeaseFence),
    /// Was not holding (or just lost it) and acquired it now.
    Acquired(LeaseGrant),
    /// Held the lease until this tick; someone else owns it now.
    Lost {
        previous: LeaseFence,
        holder: Option<LeaseRow>,
    },
    /// Not holding, and someone else does.
    HeldByOther(LeaseRow),
}

pub struct LeaseService {
    repo: LeaseRepository,
    name: String,
    owner: LeaseOwner,
    clock: LeaseClock,
    fence: Mutex<Option<LeaseFence>>,
    /// The fence the latest new holding (not a renewal) started with, and whether
    /// that grant allowed exclusive startup (docs/123 §5.2, S8b-4).
    opened: Mutex<Option<(LeaseFence, bool)>>,
    on_acquired: Mutex<Option<LeaseAcquiredHook>>,
}

impl LeaseService {
    pub fn new(repo: LeaseRepository, owner: LeaseOwner) -> Self {
        Self::with_clock(repo, owner, Arc::new(Utc::now))
    }

    pub fn with_clock(repo: LeaseRepository, owner: LeaseOwner, clock: LeaseClock) -> Self {
        Self {
            repo,
            name: ORCHESTRATION_LEASE_NAME.to_string(),
            owner,
            clock,
            fence: Mutex::new(None),
            opened: Mutex::new(None),
            on_acquired: Mutex::new(None),
        }
    }

    pub fn owner(&self) -> &LeaseOwner {
        &self.owner
    }

    /// The fence from the last successful acquire / heartbeat, if any.
    pub fn fence(&self) -> Option<LeaseFence> {
        self.fence
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn set_fence(&self, fence: Option<LeaseFence>) {
        *self.fence.lock().unwrap_or_else(|error| error.into_inner()) = fence;
    }

    /// Whether the grant that opened `fence`'s holding (this service's acquire) was a
    /// clean handover, i.e. [`LeaseGrant::allows_exclusive_startup`]. A renewal of the
    /// same fence keeps the original answer; an unknown fence is `false`.
    pub fn grant_allows_exclusive_startup(&self, fence: &LeaseFence) -> bool {
        matches!(
            &*self.opened.lock().unwrap_or_else(|error| error.into_inner()),
            Some((opened, true)) if opened == fence
        )
    }

    /// [`Self::grant_allows_exclusive_startup`] for the currently cached fence:
    /// `false` while not holding.
    pub fn holding_allows_exclusive_startup(&self) -> bool {
        self.fence()
            .is_some_and(|fence| self.grant_allows_exclusive_startup(&fence))
    }

    /// Install (or clear) the hook [`LeaseHeartbeat`] calls on [`LeaseTick::Acquired`].
    pub fn set_on_acquired(&self, hook: Option<LeaseAcquiredHook>) {
        *self
            .on_acquired
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = hook;
    }

    fn notify_acquired(&self) {
        let hook = self
            .on_acquired
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(hook) = hook {
            hook();
        }
    }

    pub fn acquire(&self) -> AppResult<AcquireOutcome> {
        let outcome = match self.repo.try_acquire(&self.name, &self.owner, &*self.clock) {
            Ok(outcome) => outcome,
            Err(error) => {
                self.set_fence(None);
                return Err(error);
            }
        };
        match &outcome {
            AcquireOutcome::Acquired(grant) => {
                let mut opened = self
                    .opened
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if opened.as_ref().map(|(fence, _)| fence) != Some(&grant.fence) {
                    *opened = Some((grant.fence.clone(), grant.allows_exclusive_startup()));
                }
                drop(opened);
                self.set_fence(Some(grant.fence.clone()));
            }
            AcquireOutcome::HeldByOther(_) => self.set_fence(None),
        }
        Ok(outcome)
    }

    /// `Ok(false)` = not holding (never acquired, released, or taken over).
    /// `Err` = could not tell; the cached fence is dropped either way (fail closed),
    /// and the next [`Self::tick`] tries to acquire again (a renewal if still ours).
    pub fn heartbeat(&self) -> AppResult<bool> {
        let Some(fence) = self.fence() else {
            return Ok(false);
        };
        let renewed = self.repo.heartbeat(&self.name, &fence, &*self.clock);
        if !matches!(renewed, Ok(true)) {
            self.set_fence(None);
        }
        renewed
    }

    /// Release after draining. `false` = there was nothing of ours to release.
    pub fn release(&self) -> AppResult<bool> {
        let Some(fence) = self.fence() else {
            return Ok(false);
        };
        self.set_fence(None);
        self.repo.release(&self.name, &fence, &*self.clock)
    }

    /// Release without a drain (`released_clean` stays 0). `false` = nothing of ours.
    pub fn release_unclean(&self) -> AppResult<bool> {
        let Some(fence) = self.fence() else {
            return Ok(false);
        };
        self.set_fence(None);
        self.repo.release_unclean(&self.name, &fence, &*self.clock)
    }

    /// Ask the database whether the *currently cached* fence still owns the lease.
    /// To check work that captured an epoch earlier (S4: a dispatch job), use
    /// [`Self::holds_fence`] with that captured fence instead: the cache may have
    /// moved on to a newer epoch of ours in the meantime.
    pub fn holds(&self) -> AppResult<bool> {
        match self.fence() {
            Some(fence) => self.repo.holds(&fence),
            None => Ok(false),
        }
    }

    /// Ask the database whether `fence` (epoch + owner, as captured by the caller)
    /// still owns the lease. Same clause as [`lease_fence_clause`].
    pub fn holds_fence(&self, fence: &LeaseFence) -> AppResult<bool> {
        self.repo.holds(fence)
    }

    /// Renew exactly `fence` (no cache, no re-acquire). `Ok(false)` = that term is over.
    /// Route B hosts (S8) use this through [`TermHeartbeat`]: a term that lost its lease
    /// must end, never silently continue under a newer epoch.
    pub fn renew_fence(&self, fence: &LeaseFence) -> AppResult<bool> {
        self.repo.heartbeat(&self.name, fence, &*self.clock)
    }

    /// Release exactly `fence` (clean = drained). `Ok(false)` = it was not ours any more.
    pub fn release_fence(&self, fence: &LeaseFence, clean: bool) -> AppResult<bool> {
        if clean {
            self.repo.release(&self.name, fence, &*self.clock)
        } else {
            self.repo.release_unclean(&self.name, fence, &*self.clock)
        }
    }

    /// One heartbeat period: renew if holding, otherwise (or if just lost) try to acquire.
    pub fn tick(&self) -> AppResult<LeaseTick> {
        let lost = match self.fence() {
            Some(fence) => {
                if self.heartbeat()? {
                    return Ok(LeaseTick::Renewed(fence));
                }
                Some(fence)
            }
            None => None,
        };
        match (self.acquire()?, lost) {
            (AcquireOutcome::Acquired(grant), _) => Ok(LeaseTick::Acquired(grant)),
            (AcquireOutcome::HeldByOther(row), Some(previous)) => Ok(LeaseTick::Lost {
                previous,
                holder: Some(row),
            }),
            (AcquireOutcome::HeldByOther(row), None) => Ok(LeaseTick::HeldByOther(row)),
        }
    }
}

/// Log one tick; `enforce` only raises "held by other" to warn.
fn log_tick(tick: &AppResult<LeaseTick>, enforce: bool) {
    match tick {
        Ok(LeaseTick::Renewed(fence)) => debug!(epoch = fence.epoch, "[lease] heartbeat"),
        Ok(LeaseTick::Acquired(grant)) => info!(
            epoch = grant.fence.epoch,
            renewed = grant.renewed,
            took_over_expired = grant.took_over_expired,
            previous_released_clean = grant.previous_released_clean,
            exclusive_startup_allowed = grant.allows_exclusive_startup(),
            "[lease] orchestration lease acquired"
        ),
        Ok(LeaseTick::Lost { previous, holder }) => warn!(
            epoch = previous.epoch,
            holder = ?holder.as_ref().and_then(|row| row.owner_id.clone()),
            holder_epoch = ?holder.as_ref().map(|row| row.epoch),
            enforce,
            "[lease] orchestration lease lost to another process (S1: not blocking)"
        ),
        Ok(LeaseTick::HeldByOther(row)) if enforce => warn!(
            holder = ?row.owner_id,
            holder_kind = ?row.owner_kind,
            epoch = row.epoch,
            "[lease] orchestration lease held by another process (S1: not blocking)"
        ),
        Ok(LeaseTick::HeldByOther(row)) => info!(
            holder = ?row.owner_id,
            holder_kind = ?row.owner_kind,
            epoch = row.epoch,
            "[lease] orchestration lease held by another process"
        ),
        Err(error) => warn!(%error, "[lease] orchestration lease tick failed"),
    }
}

/// Background heartbeat: ticks at once, then every [`LEASE_HEARTBEAT_INTERVAL`].
///
/// Every tick runs on the blocking pool (SQLite may wait up to the busy timeout),
/// never on a runtime worker. The loop awaits each tick to completion before it
/// looks at the stop signal again, so once [`Self::stop_and_release`] has joined
/// the loop no database call of ours is in flight and the release cannot be
/// followed by a stray re-acquire.
pub struct LeaseHeartbeat {
    service: Arc<LeaseService>,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
    first_attempt: watch::Receiver<bool>,
}

impl LeaseHeartbeat {
    /// Start the loop on the current tokio runtime.
    pub fn spawn(service: Arc<LeaseService>, enforce: bool) -> Self {
        Self::spawn_every(service, enforce, LEASE_HEARTBEAT_INTERVAL)
    }

    /// [`Self::spawn`] with a custom period (tests).
    pub fn spawn_every(
        service: Arc<LeaseService>,
        enforce: bool,
        period: std::time::Duration,
    ) -> Self {
        let (stop, stop_rx) = watch::channel(false);
        let (first_tx, first_rx) = watch::channel(false);
        let task = tokio::spawn(heartbeat_loop(
            service.clone(),
            enforce,
            period,
            stop_rx,
            first_tx,
        ));
        Self {
            service,
            stop,
            task,
            first_attempt: first_rx,
        }
    }

    pub fn service(&self) -> &Arc<LeaseService> {
        &self.service
    }

    /// Resolves once the first acquire attempt has finished, whatever its outcome
    /// (acquired, held by another process, or an error). Later calls return at once.
    pub async fn first_attempt(&mut self) {
        let mut signal = self.first_attempt_signal();
        // Err = the loop ended before its first tick; the attempt is over too.
        let _ = signal.wait_for(|done| *done).await;
    }

    /// The same signal as [`Self::first_attempt`], for a task that does not own the
    /// heartbeat (the desktop's driver gate). `true` once the first attempt finished;
    /// the sender is dropped if the loop stops before that.
    pub fn first_attempt_signal(&self) -> watch::Receiver<bool> {
        self.first_attempt.clone()
    }

    /// Stop ticking, wait for any in-flight tick, then release (on the blocking pool).
    /// `Ok(false)` = the lease was not ours at that point.
    pub async fn stop_and_release(self) -> AppResult<bool> {
        self.stop_then(LeaseService::release).await
    }

    /// [`Self::stop_and_release`] without claiming a drain (`released_clean` stays 0).
    pub async fn stop_and_release_unclean(self) -> AppResult<bool> {
        self.stop_then(LeaseService::release_unclean).await
    }

    async fn stop_then(self, release: fn(&LeaseService) -> AppResult<bool>) -> AppResult<bool> {
        let _ = self.stop.send(true);
        let _ = self.task.await;
        let service = self.service;
        tokio::task::spawn_blocking(move || release(&service))
            .await
            .map_err(|error| AppError::from(format!("lease release task failed: {error}")))?
    }
}

/// Renew-only heartbeat for one hosting **term** (route B S8, docs/123 §5.2).
///
/// Unlike [`LeaseHeartbeat`] (S1's desktop default, which re-acquires after a loss and
/// keeps going under whatever epoch it gets), a term heartbeat renews exactly the fence
/// it was given. The first renewal that does not succeed — taken over, released, or an
/// error (cannot tell, fail closed) — ends the term: [`Self::lost`] flips to `true` and
/// the loop stops. Release is always against the captured fence, so a term can never
/// hand over a later epoch it did not drain.
pub struct TermHeartbeat {
    service: Arc<LeaseService>,
    fence: LeaseFence,
    stop: watch::Sender<bool>,
    lost: watch::Receiver<bool>,
    task: JoinHandle<()>,
}

impl TermHeartbeat {
    /// Start renewing `fence` every `period` (first renewal one period from now:
    /// the grant itself just wrote the heartbeat). Needs a tokio runtime.
    pub fn spawn(
        service: Arc<LeaseService>,
        fence: LeaseFence,
        period: std::time::Duration,
    ) -> Self {
        let (stop, mut stop_rx) = watch::channel(false);
        let (lost_tx, lost) = watch::channel(false);
        let ticking = service.clone();
        let renewing = fence.clone();
        let task = tokio::spawn(async move {
            let mut interval =
                tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    biased;
                    _ = stop_rx.changed() => break,
                    _ = interval.tick() => {}
                }
                if *stop_rx.borrow() {
                    break;
                }
                let service = ticking.clone();
                let fence = renewing.clone();
                let renewed = tokio::task::spawn_blocking(move || service.renew_fence(&fence))
                    .await
                    .unwrap_or_else(|error| {
                        Err(AppError::from(format!("lease renew task failed: {error}")))
                    });
                match renewed {
                    Ok(true) => debug!(epoch = renewing.epoch, "[lease] term heartbeat"),
                    other => {
                        warn!(epoch = renewing.epoch, result = ?other,
                            "[lease] term lease not renewed; the term is over");
                        let _ = lost_tx.send(true);
                        break;
                    }
                }
            }
        });
        Self {
            service,
            fence,
            stop,
            lost,
            task,
        }
    }

    pub fn fence(&self) -> &LeaseFence {
        &self.fence
    }

    /// `true` once a renewal failed. Never goes back to `false`.
    pub fn lost(&self) -> watch::Receiver<bool> {
        self.lost.clone()
    }

    /// Stop scheduling renewals without releasing the fence. An in-flight renewal can
    /// finish, but cannot delay listener or manifest retirement. Dropping the stopped
    /// heartbeat leaves the lease to expire for an unclean takeover.
    pub fn stop_renewing(&self) {
        let _ = self.stop.send(true);
    }

    /// Stop renewing (waits for an in-flight renewal), then release the captured fence.
    /// `Ok(false)` = it was not ours any more.
    pub async fn stop_and_release(self, clean: bool) -> AppResult<bool> {
        self.stop_renewing();
        let _ = self.task.await;
        let service = self.service;
        let fence = self.fence;
        tokio::task::spawn_blocking(move || service.release_fence(&fence, clean))
            .await
            .map_err(|error| AppError::from(format!("lease release task failed: {error}")))?
    }
}

async fn heartbeat_loop(
    service: Arc<LeaseService>,
    enforce: bool,
    period: std::time::Duration,
    mut stop: watch::Receiver<bool>,
    first_attempt: watch::Sender<bool>,
) {
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut first_attempt = Some(first_attempt);
    let mut last_quiet: Option<i64> = None;
    loop {
        tokio::select! {
            biased;
            _ = stop.changed() => break,
            _ = interval.tick() => {}
        }
        if *stop.borrow() {
            break;
        }
        let ticking = service.clone();
        let tick = tokio::task::spawn_blocking(move || ticking.tick())
            .await
            .unwrap_or_else(|error| {
                Err(AppError::from(format!("lease tick task failed: {error}")))
            });
        if let Some(done) = first_attempt.take() {
            let _ = done.send(true);
        }
        // Not holding before this tick, holding now: whoever waits for the lease
        // (the enforcing workflow driver) may start at once (S8b-4).
        if matches!(tick, Ok(LeaseTick::Acquired(_))) {
            service.notify_acquired();
        }
        // Repeated "held by other" at the same epoch is logged once.
        let quiet = match &tick {
            Ok(LeaseTick::HeldByOther(row)) => Some(row.epoch),
            _ => None,
        };
        if quiet.is_none() || quiet != last_quiet {
            log_tick(&tick, enforce);
        }
        last_quiet = quiet;
    }
}

#[cfg(test)]
#[path = "orchestration_lease_service_tests.rs"]
mod tests;
