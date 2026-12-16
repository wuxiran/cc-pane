use super::*;

fn entry(
    id: &str,
    viewer_age: Duration,
    output_age: Duration,
    now: Instant,
    now_epoch_millis: u64,
    subscribed: bool,
    status: SessionStatus,
) -> ReaperEntry {
    ReaperEntry {
        session_id: id.to_string(),
        last_viewer_activity: now - viewer_age,
        has_active_subscriber: subscribed,
        has_live_owner: false,
        status,
        last_output_at: now_epoch_millis.saturating_sub(output_age.as_millis() as u64),
    }
}

#[test]
fn a_live_claim_protects_an_unsubscribed_idle_session() {
    let now = Instant::now();
    let mut owned = entry(
        "owned",
        Duration::from_secs(3600),
        Duration::from_secs(3600),
        now,
        10_000_000,
        false,
        SessionStatus::Idle,
    );
    owned.has_live_owner = true;
    assert!(select_expired(&[owned], Duration::from_secs(60), now, 10_000_000).is_empty());
}

#[test]
fn expired_sessions_are_returned_fifo_oldest_first() {
    let now = Instant::now();
    let now_epoch_millis = 10_000_000;
    let ttl = Duration::from_secs(600);
    let entries = vec![
        entry(
            "newer",
            Duration::from_secs(700),
            Duration::from_secs(700),
            now,
            now_epoch_millis,
            false,
            SessionStatus::Idle,
        ),
        entry(
            "oldest",
            Duration::from_secs(900),
            Duration::from_secs(900),
            now,
            now_epoch_millis,
            false,
            SessionStatus::Idle,
        ),
        entry(
            "fresh",
            Duration::from_secs(100),
            Duration::from_secs(900),
            now,
            now_epoch_millis,
            false,
            SessionStatus::Idle,
        ),
    ];

    let expired = select_expired(&entries, ttl, now, now_epoch_millis);

    assert_eq!(expired, vec!["oldest".to_string(), "newer".to_string()]);
}

#[test]
fn active_subscriber_exempts_session_regardless_of_age() {
    let now = Instant::now();
    let now_epoch_millis = 10_000_000;
    let ttl = Duration::from_secs(60);
    let entries = vec![entry(
        "watched",
        Duration::from_secs(9999),
        Duration::from_secs(9999),
        now,
        now_epoch_millis,
        true,
        SessionStatus::Idle,
    )];

    assert!(select_expired(&entries, ttl, now, now_epoch_millis).is_empty());
}

#[test]
fn busy_status_and_recent_output_exempt_session() {
    let now = Instant::now();
    let now_epoch_millis = 10_000_000;
    let ttl = Duration::from_secs(600);
    let entries = vec![
        entry(
            "busy",
            Duration::from_secs(9999),
            Duration::from_secs(9999),
            now,
            now_epoch_millis,
            false,
            SessionStatus::ToolRunning,
        ),
        entry(
            "recent-output",
            Duration::from_secs(9999),
            Duration::from_secs(10),
            now,
            now_epoch_millis,
            false,
            SessionStatus::Idle,
        ),
    ];

    assert!(select_expired(&entries, ttl, now, now_epoch_millis).is_empty());
}

#[test]
fn sweep_ttl_respects_disabled_flag_and_zero() {
    use cc_panes_core::models::settings::TerminalSettings;

    let mut terminal = TerminalSettings {
        daemon_orphan_ttl_minutes: 120,
        daemon_orphan_reaper_disabled: false,
        ..TerminalSettings::default()
    };
    assert_eq!(sweep_ttl(&terminal), Some(Duration::from_secs(120 * 60)));

    terminal.daemon_orphan_reaper_disabled = true;
    assert_eq!(sweep_ttl(&terminal), None);

    terminal.daemon_orphan_reaper_disabled = false;
    terminal.daemon_orphan_ttl_minutes = 0;
    assert_eq!(sweep_ttl(&terminal), None);
}

#[test]
fn session_exactly_at_ttl_is_not_expired() {
    let now = Instant::now();
    let now_epoch_millis = 10_000_000;
    let ttl = Duration::from_secs(600);
    let entries = vec![entry(
        "edge",
        Duration::from_secs(600),
        Duration::from_secs(600),
        now,
        now_epoch_millis,
        false,
        SessionStatus::Idle,
    )];

    assert!(select_expired(&entries, ttl, now, now_epoch_millis).is_empty());
}
