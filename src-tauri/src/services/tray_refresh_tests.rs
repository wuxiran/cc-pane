use super::*;
use std::sync::mpsc;

#[test]
fn slow_leading_refresh_is_off_thread_and_events_coalesce_without_overlap() {
    let scheduler = TrayRefresh::new(Duration::from_millis(1));
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let caller = std::thread::current().id();
    scheduler.request(move || {
        started_tx.send(std::thread::current().id()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    });
    assert_ne!(
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        caller
    );
    for _ in 0..100 {
        scheduler.request(|| panic!("existing worker must own the rebuild"));
    }
    assert!(started_rx.try_recv().is_err());
    release_tx.send(()).unwrap();
    started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    release_tx.send(()).unwrap();
    assert!(started_rx.recv_timeout(Duration::from_millis(50)).is_err());
}
