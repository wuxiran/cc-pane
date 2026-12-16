use super::SessionIndexService;
use crate::repository::{Database, HistoryRepository, SessionIndexRepository};
use crate::services::{LaunchHistoryService, WorkspaceService};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// docs/123 S2b（Codex S2 第二轮 #10）：门关着时后台扫描在碰库之前就返回。
#[tokio::test]
async fn closed_gate_skips_the_background_scan() {
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let workspaces = tempfile::tempdir().expect("workspaces");
    let service = Arc::new(SessionIndexService::new(
        Arc::new(SessionIndexRepository::new(db.clone())),
        Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
            db.clone(),
        )))),
        Arc::new(WorkspaceService::new(workspaces.path().to_path_buf())),
    ));
    let asked = Arc::new(AtomicUsize::new(0));
    let counter = asked.clone();
    service.set_background_write_gate(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        None
    });
    service.clone().refresh_from_cache_logged().await;
    assert_eq!(asked.load(Ordering::SeqCst), 1, "gate consulted once");
    assert_eq!(
        service.last_scan_report(),
        Default::default(),
        "no scan ran while the gate was closed"
    );
}
