//! Orchestration host lease service (docs/123 §5.2, route B step S1).
//!
//! Wraps [`LeaseRepository`] with one owner identity and an injectable clock, and
//! keeps the current [`LeaseFence`] in memory for callers that need to fence SQL.
//! [`run_lease_heartbeat`] keeps the lease alive (re-acquiring when it was lost)
//! until it is aborted; the caller then releases.
//!
//! S1 is behaviour-neutral: nothing is gated on holding the lease yet. The
//! `enforce` flag only changes how loudly losing it is logged (S4 / S8 will gate).

use crate::models::orchestration_lease::*;
use crate::repository::LeaseRepository;
use crate::utils::error::AppResult;
use chrono::{DateTime, Utc};
use std::sync::{Arc, Mutex};
use tracing::{debug, info, warn};

pub type LeaseClock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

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

    pub fn acquire(&self) -> AppResult<AcquireOutcome> {
        let outcome = self
            .repo
            .try_acquire(&self.name, &self.owner, (self.clock)())?;
        match &outcome {
            AcquireOutcome::Acquired(grant) => self.set_fence(Some(grant.fence.clone())),
            AcquireOutcome::HeldByOther(_) => self.set_fence(None),
        }
        Ok(outcome)
    }

    /// `false` = not holding (never acquired, released, or taken over).
    pub fn heartbeat(&self) -> AppResult<bool> {
        let Some(fence) = self.fence() else {
            return Ok(false);
        };
        let renewed = self.repo.heartbeat(&self.name, &fence, (self.clock)())?;
        if !renewed {
            self.set_fence(None);
        }
        Ok(renewed)
    }

    /// Release after draining. `false` = there was nothing of ours to release.
    pub fn release(&self) -> AppResult<bool> {
        let Some(fence) = self.fence() else {
            return Ok(false);
        };
        self.set_fence(None);
        self.repo.release(&self.name, &fence, (self.clock)())
    }

    /// Ask the database whether our fence still owns the lease.
    pub fn holds(&self) -> AppResult<bool> {
        match self.fence() {
            Some(fence) => self.repo.holds(&fence),
            None => Ok(false),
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

/// Heartbeat loop: tick immediately, then every [`LEASE_HEARTBEAT_INTERVAL`].
///
/// Runs until the task is aborted. Each tick is synchronous (no await inside), so
/// once an aborted handle has been awaited no tick is in flight and the caller can
/// [`LeaseService::release`] without racing a re-acquire.
pub async fn run_lease_heartbeat(service: Arc<LeaseService>, enforce: bool) {
    let mut interval = tokio::time::interval(LEASE_HEARTBEAT_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_quiet: Option<i64> = None;
    loop {
        interval.tick().await;
        let tick = service.tick();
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
