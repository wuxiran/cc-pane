use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

#[tokio::test(flavor = "current_thread")]
async fn blocked_io_keeps_dispatch_responsive_and_cancel_does_not_release_capacity() {
    static LIMIT: Semaphore = Semaphore::const_new(1);
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let first = tokio::spawn(run_with_limit(&LIMIT, move || {
        let _ = started_tx.send(());
        release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        Ok(())
    }));
    started_rx.await.unwrap();
    first.abort();
    let second_started = Arc::new(AtomicBool::new(false));
    let observed = second_started.clone();
    let second = tokio::spawn(run_with_limit(&LIMIT, move || {
        observed.store(true, Ordering::SeqCst);
        Ok(7)
    }));
    tokio::task::yield_now().await;
    assert!(!second_started.load(Ordering::SeqCst));
    release_tx.send(()).unwrap();
    assert_eq!(second.await.unwrap().unwrap(), 7);
}

#[tokio::test]
async fn io_errors_are_preserved() {
    let error = run(|| Err::<(), _>(AppError::from("fixture failure")))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("fixture failure"));
}
