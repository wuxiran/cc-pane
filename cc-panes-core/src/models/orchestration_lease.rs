//! Orchestration host lease (docs/123 §5.2, route B step S1).
//!
//! One row in `orchestration_leases` (V53) says which process is the orchestration
//! host. The holder heartbeats every [`LEASE_HEARTBEAT_INTERVAL`]; a heartbeat older
//! than [`LEASE_TTL`] may be taken over. Every change of holder bumps `epoch`, the
//! fencing token: writes that AND in [`lease_fence_clause`] stop matching the moment
//! another process takes the lease.

use chrono::{DateTime, Duration, Utc};

/// The only lease row today.
pub const ORCHESTRATION_LEASE_NAME: &str = "orchestration";

/// How often the holder renews its heartbeat.
pub const LEASE_HEARTBEAT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);

/// A heartbeat older than this may be taken over by another process.
pub const LEASE_TTL: Duration = Duration::seconds(30);

/// How far a heartbeat may sit in the future before it is distrusted.
///
/// Holder and contenders share one machine and one wall clock, so a future heartbeat
/// means the clock jumped back after it was written. Within this bound the lease
/// stays live (expiry is delayed by at most this much). Beyond it the heartbeat is
/// treated as expired: a dead holder must not pin the lease until the clock catches
/// up (possibly years for a bogus date). A live holder that loses the lease this way
/// finds out on its next heartbeat, and the epoch bump fences its writes.
pub const LEASE_CLOCK_SKEW: Duration = Duration::seconds(60);

/// `orchestratorProtocol` this build speaks (docs/123 §4.1), written to the lease row.
pub const ORCHESTRATOR_PROTOCOL: i64 = 1;

/// Kind of process holding (or asking for) the lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseOwnerKind {
    Desktop,
    Daemon,
}

impl LeaseOwnerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Daemon => "daemon",
        }
    }
}

/// Identity a process presents when it asks for the lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseOwner {
    /// Unique per process lifetime (desktop: `app_instance_id()`).
    pub id: String,
    pub kind: LeaseOwnerKind,
    pub pid: u32,
    /// When this process became host (= manifest `startedAt`, epoch milliseconds).
    pub started_at: i64,
    pub protocol: i64,
}

/// Proof of holding the lease: SQL guarded by [`lease_fence_clause`] binds both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseFence {
    pub epoch: i64,
    pub owner_id: String,
}

/// The lease row as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseRow {
    pub name: String,
    pub owner_id: Option<String>,
    pub owner_kind: Option<String>,
    pub pid: Option<i64>,
    pub started_at: Option<i64>,
    pub heartbeat_at: String,
    pub epoch: i64,
    pub protocol: i64,
    pub released_clean: bool,
}

/// How a contender sees the current row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseVacancy {
    /// No holder (never held, or released).
    Free,
    /// Holder's heartbeat is older than [`LEASE_TTL`], unparsable, or too far ahead.
    Expired,
    /// Holder is alive; leave it alone.
    Live,
}

/// Classify the row for a contender at `now`.
pub fn lease_vacancy(row: &LeaseRow, now: DateTime<Utc>) -> LeaseVacancy {
    if row.owner_id.is_none() {
        return LeaseVacancy::Free;
    }
    let Ok(heartbeat) = DateTime::parse_from_rfc3339(&row.heartbeat_at) else {
        return LeaseVacancy::Expired;
    };
    let heartbeat = heartbeat.with_timezone(&Utc);
    if heartbeat - now > LEASE_CLOCK_SKEW {
        return LeaseVacancy::Expired;
    }
    if now - heartbeat >= LEASE_TTL {
        return LeaseVacancy::Expired;
    }
    LeaseVacancy::Live
}

/// A successful acquire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseGrant {
    pub fence: LeaseFence,
    /// The caller already held the lease; epoch unchanged.
    pub renewed: bool,
    /// The previous holder was still recorded but expired (crash, hang, clock jump).
    pub took_over_expired: bool,
    /// `released_clean` as it was before this acquire.
    pub previous_released_clean: bool,
}

impl LeaseGrant {
    /// docs/123 §5.2: only a lease handed over by a clean release may start the
    /// workflow driver in `RecoveryMode::ExclusiveStartup`; anything else is `Shared`.
    pub fn allows_exclusive_startup(&self) -> bool {
        !self.renewed && !self.took_over_expired && self.previous_released_clean
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcquireOutcome {
    Acquired(LeaseGrant),
    /// Someone else holds a live lease (row as read).
    HeldByOther(LeaseRow),
}

/// SQL condition that holds only while `(epoch, owner_id)` still own the lease.
///
/// AND it into an UPDATE / DELETE so the write lands only for the current holder:
/// `... WHERE id = ?1 AND {lease_fence_clause(2, 3)}`, binding
/// [`LeaseFence::epoch`] to `?2` and [`LeaseFence::owner_id`] to `?3`.
/// It checks ownership, not freshness: an expired lease that nobody took over is
/// still the holder's, and a takeover always bumps the epoch.
pub fn lease_fence_clause(epoch_param: usize, owner_param: usize) -> String {
    format!(
        "EXISTS (SELECT 1 FROM orchestration_leases \
         WHERE name = '{ORCHESTRATION_LEASE_NAME}' \
         AND epoch = ?{epoch_param} AND owner_id = ?{owner_param})"
    )
}

/// Timestamp format written to `heartbeat_at`: UTC, fixed microsecond precision.
pub fn lease_timestamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(owner: Option<&str>, heartbeat_at: &str) -> LeaseRow {
        LeaseRow {
            name: ORCHESTRATION_LEASE_NAME.to_string(),
            owner_id: owner.map(str::to_string),
            owner_kind: owner.map(|_| "desktop".to_string()),
            pid: None,
            started_at: None,
            heartbeat_at: heartbeat_at.to_string(),
            epoch: 3,
            protocol: 1,
            released_clean: false,
        }
    }

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    /// TTL and skew boundaries pinned with literal seconds (29 / 30, 60 / 61).
    #[test]
    fn vacancy_bounds_ttl_and_skew() {
        let now = at("2026-12-14T10:00:00Z");
        let live = |hb: &str| lease_vacancy(&row(Some("a"), hb), now);
        assert_eq!(live("2026-12-14T09:59:31Z"), LeaseVacancy::Live);
        assert_eq!(live("2026-12-14T09:59:30.000001Z"), LeaseVacancy::Live);
        assert_eq!(live("2026-12-14T09:59:30Z"), LeaseVacancy::Expired);
        assert_eq!(live("2026-12-14T09:00:00Z"), LeaseVacancy::Expired);
        // Clock went back: a heartbeat up to 60 s ahead is still live ...
        assert_eq!(live("2026-12-14T10:01:00Z"), LeaseVacancy::Live);
        // ... further ahead is distrusted, not honoured until the clock catches up.
        assert_eq!(live("2026-12-14T10:01:01Z"), LeaseVacancy::Expired);
        assert_eq!(live("2099-01-01T00:00:00Z"), LeaseVacancy::Expired);
        // Other RFC 3339 spellings parse; garbage counts as expired.
        assert_eq!(live("2026-12-14T11:59:50+02:00"), LeaseVacancy::Live);
        assert_eq!(live("not a time"), LeaseVacancy::Expired);
        assert_eq!(
            lease_vacancy(&row(None, "2026-12-14T10:00:00Z"), now),
            LeaseVacancy::Free
        );
    }

    #[test]
    fn exclusive_startup_needs_a_clean_handover() {
        let grant = |renewed, took_over_expired, previous_released_clean| LeaseGrant {
            fence: LeaseFence {
                epoch: 1,
                owner_id: "a".into(),
            },
            renewed,
            took_over_expired,
            previous_released_clean,
        };
        assert!(grant(false, false, true).allows_exclusive_startup());
        assert!(!grant(false, false, false).allows_exclusive_startup());
        assert!(!grant(false, true, true).allows_exclusive_startup());
        assert!(!grant(true, false, true).allows_exclusive_startup());
    }

    #[test]
    fn fence_clause_binds_the_given_params() {
        let clause = lease_fence_clause(4, 7);
        assert!(clause.contains("epoch = ?4"));
        assert!(clause.contains("owner_id = ?7"));
        assert!(clause.contains("name = 'orchestration'"));
    }

    #[test]
    fn timestamps_are_fixed_width_utc() {
        assert_eq!(
            lease_timestamp(at("2026-12-14T11:00:00+01:00")),
            "2026-12-14T10:00:00.000000Z"
        );
    }
}
