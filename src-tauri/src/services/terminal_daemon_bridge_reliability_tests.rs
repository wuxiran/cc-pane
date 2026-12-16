use super::*;
use std::collections::VecDeque;

#[test]
fn websocket_status_poll_runs_every_tick_when_visible_and_every_sixth_when_hidden() {
    assert!((1..=12).all(|tick| websocket_status_poll_due(tick, false)));
    let hidden: Vec<usize> = (1..=12)
        .filter(|&tick| websocket_status_poll_due(tick, true))
        .collect();
    assert_eq!(hidden, vec![6, 12]);
}

fn test_retry_policy(max_attempts: usize, max_concurrent: usize) -> ConnectRetryPolicy {
    ConnectRetryPolicy {
        max_attempts,
        connect_timeout: Duration::from_secs(1),
        initial_backoff: Duration::ZERO,
        max_backoff: Duration::ZERO,
        max_concurrent,
    }
}

#[tokio::test]
async fn websocket_connect_retries_are_bounded_then_allow_a_scheduled_probe() {
    let telemetry = BridgeTelemetry::new(4);
    let calls = Arc::new(AtomicUsize::new(0));
    let connector_calls = calls.clone();

    let result: anyhow::Result<()> =
        connect_with_retry(test_retry_policy(3, 4), telemetry.clone(), move || {
            connector_calls.fetch_add(1, Ordering::SeqCst);
            async { anyhow::bail!("mock connect failure") }
        })
        .await;

    assert!(result.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(
        telemetry.stats(),
        BridgeConnectStats {
            connect_attempts: 3,
            connect_failures: 3,
            active_connects: 0,
            max_concurrent_connects: 1,
        }
    );

    let mut mode = BridgeMode::Connecting;
    assert_eq!(mode, BridgeMode::Connecting);
    mode.enter_polling();
    assert_eq!(mode, BridgeMode::Polling);
}

#[tokio::test(start_paused = true)]
async fn reconnect_waits_between_rounds_and_recovers_after_an_outage() {
    let telemetry = BridgeTelemetry::new(1);
    let calls = Arc::new(AtomicUsize::new(0));
    let connector_calls = calls.clone();
    let task = tokio::spawn(reconnect_when_available(
        test_retry_policy(1, 1),
        telemetry.clone(),
        move || {
            let call = connector_calls.fetch_add(1, Ordering::SeqCst);
            async move {
                if call == 0 {
                    anyhow::bail!("offline")
                } else {
                    Ok(42)
                }
            }
        },
    ));
    tokio::task::yield_now().await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    tokio::time::advance(RECONNECT_INTERVAL).await;
    tokio::task::yield_now().await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(!task.is_finished());
    tokio::time::advance(RECONNECT_INTERVAL).await;
    assert_eq!(task.await.unwrap(), 42);
    assert_eq!(telemetry.stats().active_connects, 0);
}

#[tokio::test]
async fn websocket_connect_mock_sequence_succeeds_before_retry_limit() {
    let telemetry = BridgeTelemetry::new(4);
    let mut outcomes = VecDeque::from([Err("first"), Err("second"), Ok(42_u8)]);

    let connected = connect_with_retry(test_retry_policy(3, 4), telemetry.clone(), move || {
        let outcome = outcomes
            .pop_front()
            .expect("connector called at most three times");
        async move { outcome.map_err(anyhow::Error::msg) }
    })
    .await
    .expect("third attempt should connect");

    assert_eq!(connected, 42);
    assert_eq!(telemetry.stats().connect_attempts, 3);
    assert_eq!(telemetry.stats().connect_failures, 2);
    assert_eq!(telemetry.stats().active_connects, 0);
}

#[tokio::test]
async fn timed_out_connect_releases_active_slot() {
    let telemetry = BridgeTelemetry::new(1);
    let policy = ConnectRetryPolicy {
        max_attempts: 1,
        connect_timeout: Duration::from_millis(1),
        initial_backoff: Duration::ZERO,
        max_backoff: Duration::ZERO,
        max_concurrent: 1,
    };

    let result: anyhow::Result<()> = connect_with_retry(policy, telemetry.clone(), || async {
        std::future::pending().await
    })
    .await;

    assert!(result.is_err());
    assert_eq!(telemetry.stats().connect_attempts, 1);
    assert_eq!(telemetry.stats().connect_failures, 1);
    assert_eq!(telemetry.stats().active_connects, 0);
}

#[test]
fn websocket_retry_backoff_is_exponential_and_capped() {
    let policy = ConnectRetryPolicy {
        max_attempts: 6,
        connect_timeout: Duration::from_secs(3),
        initial_backoff: Duration::from_millis(250),
        max_backoff: Duration::from_secs(1),
        max_concurrent: 4,
    };

    assert_eq!(policy.backoff_after_failure(1), Duration::from_millis(250));
    assert_eq!(policy.backoff_after_failure(2), Duration::from_millis(500));
    assert_eq!(policy.backoff_after_failure(3), Duration::from_secs(1));
    assert_eq!(policy.backoff_after_failure(4), Duration::from_secs(1));
}

#[tokio::test]
async fn websocket_handshakes_respect_global_concurrency_limit() {
    let telemetry = BridgeTelemetry::new(2);
    let release = Arc::new(Semaphore::new(0));
    let mut tasks = Vec::new();

    for _ in 0..6 {
        let task_telemetry = telemetry.clone();
        let task_release = release.clone();
        tasks.push(tokio::spawn(async move {
            connect_with_retry(test_retry_policy(1, 2), task_telemetry, move || {
                let connector_release = task_release.clone();
                async move {
                    connector_release
                        .acquire()
                        .await
                        .expect("test release semaphore open")
                        .forget();
                    Ok::<_, anyhow::Error>(())
                }
            })
            .await
        }));
    }

    tokio::time::timeout(Duration::from_secs(1), async {
        while telemetry.stats().active_connects < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("two handshakes should enter connector");
    assert_eq!(telemetry.stats().active_connects, 2);
    assert_eq!(telemetry.stats().max_concurrent_connects, 2);

    release.add_permits(6);
    for task in tasks {
        task.await
            .expect("connect task should not panic")
            .expect("mock connector should succeed");
    }

    assert_eq!(telemetry.stats().active_connects, 0);
    assert_eq!(telemetry.stats().max_concurrent_connects, 2);
}

#[test]
fn polling_schedule_separates_snapshot_and_status_requests() {
    let mut schedule = PollingSchedule::default();

    assert_eq!(schedule.next_work(), PollWork::SnapshotAndStatus);
    for _ in 0..4 {
        assert_eq!(schedule.next_work(), PollWork::SnapshotOnly);
    }
    assert_eq!(schedule.next_work(), PollWork::SnapshotAndStatus);
    assert_eq!(POLL_INTERVAL, Duration::from_secs(1));
}

#[test]
fn bridge_stats_count_each_session_mode() {
    let telemetry = BridgeTelemetry::new(4);
    telemetry.record_fallback();

    let stats = telemetry.bridge_stats([
        BridgeMode::Connecting,
        BridgeMode::Websocket,
        BridgeMode::Polling,
        BridgeMode::Polling,
    ]);

    assert_eq!(stats.tracked_sessions, 4);
    assert_eq!(stats.connecting_sessions, 1);
    assert_eq!(stats.websocket_sessions, 1);
    assert_eq!(stats.polling_sessions, 2);
    assert_eq!(stats.fallbacks, 1);
    assert_eq!(stats.connect_attempts, 0);
    assert_eq!(stats.active_connects, 0);
}
