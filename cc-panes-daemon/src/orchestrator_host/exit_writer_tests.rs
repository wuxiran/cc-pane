use super::*;
use crate::orchestrator_control::OrchestratorControl;
use std::collections::HashSet;
use std::sync::atomic::AtomicUsize;

/// An exit seen before any term installed a writer is buffered, not dropped.
#[tokio::test]
async fn exits_before_the_first_term_are_buffered() {
    let dir = tempfile::tempdir().unwrap();
    let control = OrchestratorControl::default();
    control.enable_exit_queue(dir.path());
    control.terminal_exit("early", 3);
    let queue = control.exits.get().expect("queue exists before any term");
    assert_eq!(
        queue.pending.lock().entries.get("early").map(|e| e.code),
        Some(3)
    );
}

struct FakeHost {
    up: AtomicBool,
    attempts: AtomicUsize,
    delivered: Mutex<HashSet<String>>,
}

fn queue_with(host: &Arc<FakeHost>) -> Arc<ExitQueue> {
    let host = host.clone();
    ExitQueue::with_attempt(
        PathBuf::new(),
        Box::new(move |_, session, _| {
            let host = host.clone();
            Box::pin(async move {
                host.attempts.fetch_add(1, Ordering::SeqCst);
                if !host.up.load(Ordering::SeqCst) {
                    return Err("no host".to_owned());
                }
                host.delivered.lock().insert(session);
                Ok(true)
            })
        }),
    )
}

/// A long host absence with many distinct exits keeps at most the cap (the
/// newest), retries with back-off from one task, and delivers every retained
/// exit once a writer is back.
#[tokio::test(start_paused = true)]
async fn a_long_host_absence_is_bounded_and_retained_exits_are_delivered() {
    let host = Arc::new(FakeHost {
        up: AtomicBool::new(false),
        attempts: AtomicUsize::new(0),
        delivered: Mutex::default(),
    });
    let queue = queue_with(&host);
    let total = MAX_RETAINED_EXITS + 500;
    for i in 0..total {
        queue.record(&format!("s{i}"), 0);
        if i % 100 == 0 {
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    }
    // An hour without any host.
    tokio::time::sleep(Duration::from_secs(3600)).await;
    assert_eq!(queue.pending.lock().entries.len(), MAX_RETAINED_EXITS);
    assert_eq!(queue.pending.lock().order.len(), MAX_RETAINED_EXITS);
    let attempts = host.attempts.load(Ordering::SeqCst);
    assert!(
        attempts < 1000,
        "retries back off instead of scaling with exits: {attempts}"
    );

    host.up.store(true, Ordering::SeqCst);
    queue.installed.notify_one();
    for _ in 0..100 {
        if queue.pending.lock().entries.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(queue.pending.lock().entries.is_empty(), "all delivered");
    let delivered = host.delivered.lock();
    assert_eq!(delivered.len(), MAX_RETAINED_EXITS);
    assert!(
        (total - MAX_RETAINED_EXITS..total).all(|i| delivered.contains(&format!("s{i}"))),
        "the newest exits were retained and delivered"
    );
}

/// Unrelated arrivals wake the drain but must not spend another exit's
/// binding-lookup budget: an exit whose binding attaches 100 ms later, after
/// seven other exits arrived 10 ms apart, is still delivered, exactly once.
#[tokio::test(start_paused = true)]
async fn unrelated_arrivals_do_not_spend_a_waiting_exits_lookups() {
    let start = Instant::now();
    let attached_at = start + Duration::from_millis(100);
    let lookups = Arc::new(AtomicUsize::new(0));
    let delivered = Arc::new(Mutex::new(Vec::<String>::new()));
    let queue = {
        let (lookups, delivered) = (lookups.clone(), delivered.clone());
        ExitQueue::with_attempt(
            PathBuf::new(),
            Box::new(move |_, session, _| {
                let (lookups, delivered) = (lookups.clone(), delivered.clone());
                Box::pin(async move {
                    if session == "late" {
                        lookups.fetch_add(1, Ordering::SeqCst);
                        if Instant::now() < attached_at {
                            return Ok(false);
                        }
                    }
                    delivered.lock().push(session);
                    Ok(true)
                })
            }),
        )
    };
    queue.record("late", 0);
    for i in 0..7 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        queue.record(&format!("other{i}"), 0);
    }
    tokio::time::sleep(Duration::from_secs(10)).await;
    let delivered = delivered.lock();
    assert_eq!(
        delivered.iter().filter(|s| *s == "late").count(),
        1,
        "delivered exactly once after its binding attached: {delivered:?}"
    );
    assert_eq!(delivered.len(), 8, "{delivered:?}");
    assert!(queue.pending.lock().entries.is_empty());
    let lookups = lookups.load(Ordering::SeqCst);
    assert!(lookups <= 4, "paced per exit (~0/50/150 ms): {lookups}");
}

/// A drain that dies (here a panicking attempt) does not leave the queue
/// without one: the next exit starts a new drain, which delivers both.
#[tokio::test(start_paused = true)]
async fn a_dead_drain_is_replaced_by_the_next_exit() {
    let panicked = Arc::new(AtomicBool::new(false));
    let delivered = Arc::new(Mutex::new(HashSet::<String>::new()));
    let queue = {
        let (panicked, delivered) = (panicked.clone(), delivered.clone());
        ExitQueue::with_attempt(
            PathBuf::new(),
            Box::new(move |_, session, _| {
                let (panicked, delivered) = (panicked.clone(), delivered.clone());
                Box::pin(async move {
                    if !panicked.swap(true, Ordering::SeqCst) {
                        panic!("attempt blew up");
                    }
                    delivered.lock().insert(session);
                    Ok(true)
                })
            }),
        )
    };
    queue.record("first", 0);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(panicked.load(Ordering::SeqCst), "the first drain died");
    queue.record("second", 0);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let delivered = delivered.lock();
    assert!(
        delivered.contains("first") && delivered.contains("second"),
        "{delivered:?}"
    );
}
