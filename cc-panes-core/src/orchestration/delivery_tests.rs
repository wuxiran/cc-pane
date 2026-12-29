use super::{
    directive_queue::PendingDirective,
    report_queue::{PendingReportMap, PendingWorkerReport},
    test_support::*,
};
use crate::repository::{Database, TaskBindingRepository};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[test]
fn durable_delivery_preserves_order_age_report_snapshot_and_pause_decision() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queue.db");
    let open = || TaskBindingRepository::new(Arc::new(Database::new(path.clone()).unwrap()));
    let at = Instant::now() - Duration::from_secs(90);
    let first = test_pending_directive("l", "w", "worker", "first", at);
    let second = test_pending_directive("l", "w", "worker", "second", at);
    {
        let repo = open();
        let store = repo.deliveries();
        for item in [&first, &second] {
            store
                .put(&item.id, "worker", "directive", item, &[])
                .unwrap();
        }
        let mut map = PendingReportMap::new();
        let mut worker = test_pending_report_worker("w");
        worker.completion_summary = Some("explicit summary".into());
        enqueue_pending_report(&mut map, "leader", worker, at);
        let report = &map["leader"][0];
        store
            .put(report.correlation_id(), "leader", "report", report, &[])
            .unwrap();
    }
    let reopened = open();
    let store = reopened.deliveries();
    let rows = store.list("queued").unwrap();
    assert_eq!(rows.len(), 3);
    let item: PendingDirective = serde_json::from_str(&rows[0].body).unwrap();
    assert_eq!(item.id, first.id);
    assert!(item.queued_at.elapsed() >= Duration::from_secs(89));
    assert_eq!(rows[1].id, second.id);
    let report: PendingWorkerReport = serde_json::from_str(&rows[2].body).unwrap();
    assert_eq!(
        report.worker().completion_summary.as_deref(),
        Some("explicit summary")
    );
    assert_eq!(store.pause("worker", "directive").unwrap(), 2);
    assert_eq!(store.list("queued").unwrap().len(), 1);
    assert!(store
        .put(
            &item.id,
            "worker",
            "directive",
            &item,
            &[report.correlation_id()]
        )
        .is_err());
    assert_eq!(store.list("queued").unwrap().len(), 1);
    assert!(!store.finish(&item.id, "queued").unwrap());
    store.resume(&first.id, &first.id, "worker", &item).unwrap();
    assert!(store.resume(&first.id, &first.id, "worker", &item).is_err());
    assert!(store.finish(&second.id, "paused").unwrap());
    assert!(store.finish(&first.id, "queued").unwrap());
    assert!(store.finish(report.correlation_id(), "queued").unwrap());
    assert!(store.list("queued").unwrap().is_empty());
    store
        .put("notice", "worker", "inform", &"no PTY", &[])
        .unwrap();
    assert!(store.list("queued").unwrap().is_empty());
    assert_eq!(store.list("inbox").unwrap().len(), 1);
}
