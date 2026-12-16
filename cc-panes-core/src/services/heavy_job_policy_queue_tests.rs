use super::*;
#[tokio::test]
async fn release_waits_for_inflight_grant_but_other_sessions_progress() {
    let queue = Arc::new(PolicyQueue::default());
    let order = Arc::new(Mutex::new(Vec::new()));
    let (unblock, blocked) = std::sync::mpsc::channel();
    let (started_tx, started) = oneshot::channel();
    let values = order.clone();
    queue.enqueue("same", move || {
        started_tx.send(()).unwrap();
        blocked.recv().unwrap();
        values.lock().push("grant");
    });
    started.await.unwrap();
    let values = order.clone();
    let (done_tx, done) = oneshot::channel();
    queue.enqueue("same", move || {
        values.lock().push("release");
        done_tx.send(()).unwrap();
    });
    let (other_tx, other) = oneshot::channel();
    queue.enqueue("other", move || {
        other_tx.send(()).unwrap();
    });
    let independent = tokio::time::timeout(std::time::Duration::from_secs(2), other).await;
    unblock.send(()).unwrap();
    independent.expect("other sessions must progress").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), done)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(*order.lock(), vec!["grant", "release"]);
}
