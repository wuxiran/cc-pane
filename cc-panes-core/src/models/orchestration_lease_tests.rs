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
