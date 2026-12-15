use super::delivery_tests::{ask, desktop, next};
use super::*;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn open(root: &Path) -> Arc<OrchestratorControl> {
    let control = Arc::new(OrchestratorControl::default());
    control.enable_notice_store(root);
    control
}

fn path(root: &Path) -> PathBuf {
    root.join("runtime/offline-notices-v1.json")
}

fn wait_for(description: &str, mut test: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !test() {
        assert!(
            Instant::now() < deadline,
            "timeout waiting for {description}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn queued_frame(control: &OrchestratorControl, conn: u64) -> String {
    let mut rx = desktop(control, conn, 4);
    control.notices.flush(control.providers());
    let _welcome = next(&mut rx, control);
    next(&mut rx, control)
}

#[test]
fn restart_keeps_unwritten_approvals_and_drops_only_confirmed_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    {
        let control = open(root);
        let notifier = DaemonNotifier(control.clone());
        ask(&notifier);
        let pending = control.notices.snapshot();
        assert_eq!(pending[0].dedupe_key, "workflow_approval:w:1");
        // The WebSocket never confirmed this frame. A new generation should
        // replay only a digest, never the original actionable request.
        let _unconfirmed = queued_frame(&control, 1);
    }
    {
        let control = open(root);
        ask(&DaemonNotifier(control.clone()));
        assert_eq!(control.notices.snapshot().len(), 1);
        let frame = queued_frame(&control, 2);
        assert!(frame.contains("Workflow approval needed"));
        assert!(frame.contains("digest"));
        assert!(!frame.contains("private detail"));
        control.notices.written(1, &frame, control.providers());
        assert_eq!(control.notices.snapshot().len(), 1);
        control.notices.written(2, &frame, control.providers());
        assert!(control.notices.snapshot().is_empty());
    }
    let control = open(root);
    assert!(control.notices.snapshot().is_empty());
    ask(&DaemonNotifier(control.clone()));
    assert!(control.notices.snapshot().is_empty());
    let raw = fs::read_to_string(path(root)).unwrap();
    assert!(!raw.contains("workflow_approval:w:1") && !raw.contains("private detail"));
}

#[test]
fn bounded_recovery_merges_live_keys_and_prioritizes_approval() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    {
        let control = open(root);
        let notifier = DaemonNotifier(control.clone());
        ask(&notifier);
        for index in 0..60 {
            notifier.turn_end(
                &format!("session-{index}"),
                1,
                Some("confidential output"),
                None,
            );
        }
        notifier.session_exited("short", 0, None);
    }
    let control = open(root);
    let notifier = DaemonNotifier(control.clone());
    notifier.session_exited("short", 0, None);
    notifier.turn_end("session-59", 2, None, None);
    let items = control.notices.snapshot();
    assert_eq!(items.len(), LIMIT);
    assert_eq!(items.last().unwrap().count, 2);
    assert_eq!(items.last().unwrap().dedupe_key, "turn:session-59");
    assert_eq!(items.iter().map(|i| i.count).sum::<u32>(), 51);
    assert!(items.iter().all(|i| i.body.is_none()));
    let frame = queued_frame(&control, 1);
    let Some(ControlDownlink::OrchestratorEvent(event)) = ControlDownlink::parse(&frame).unwrap()
    else {
        panic!("digest")
    };
    assert_eq!(event.payload["latest"], "Workflow approval needed");
    assert_eq!(event.payload["count"], 51);
}

#[test]
fn free_form_values_and_bodies_never_reach_disk_or_a_recovered_frame() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    {
        let control = open(root);
        let notifier = DaemonNotifier(control.clone());
        let req = serde_json::from_value(serde_json::json!({
            "title":"fixture-private-title", "kind":"fixture-private-kind",
            "dedupeKey":"fixture-private-key","body":"Bearer fixture-private-token"
        }))
        .unwrap();
        notifier.trigger(req).unwrap();
        notifier.error("fixture-private-id", Some("fixture-private-error"), None);
        notifier.waiting_input(
            "fixture-private-session",
            Some("fixture-private-group".into()),
        );
    }
    let data = fs::read_to_string(path(root)).unwrap();
    assert!(!data.contains("fixture-private") && !data.contains("Bearer"));
    assert!(!data.contains("body") && !data.contains("title"));
    let control = open(root);
    let frame = queued_frame(&control, 5);
    assert!(!frame.contains("fixture-private"));
    assert!(frame.contains("Waiting for input"));
}

#[test]
fn overlapping_generations_retry_after_the_lock_is_released() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let first = open(root);
    first.notices.offline_exit(first.providers(), "first");
    let second = open(root);
    second.notices.offline_waiting(second.providers(), "second");
    assert_eq!(first.notices.snapshot().len(), 1);
    drop(first);
    wait_for("retiring writer", || second.notices.snapshot().len() == 2);
    drop(second);
    let final_owner = open(root);
    wait_for("persisted merged queue", || {
        final_owner.notices.snapshot().len() == 2
    });
}

#[test]
fn write_retry_uses_latest_snapshot_including_acknowledgements() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let control = open(root);
    // Block the rename without chmod (which is ineffective as root).
    fs::create_dir(path(root)).unwrap();
    ask(&DaemonNotifier(control.clone()));
    let frame = queued_frame(&control, 3);
    control.notices.written(3, &frame, control.providers());
    assert!(control.notices.snapshot().is_empty());
    fs::remove_dir(path(root)).unwrap();
    wait_for("successful atomic retry", || {
        path(root).is_file() && Arc::strong_count(&control) == 1
    });
    drop(control);
    let restored = open(root);
    ask(&DaemonNotifier(restored.clone()));
    assert!(restored.notices.snapshot().is_empty());
}

#[test]
fn malformed_disk_state_cannot_inject_snapshot_fields_or_block_new_records() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("runtime")).unwrap();
    fs::write(path(root),br#"{"items":[{"kind":"waiting","count":1,"id":"arbitrary text","last_at_ms":1}],"delivered_approvals":[]}"#).unwrap();
    let control = open(root);
    assert!(control.notices.snapshot().is_empty());
    control.notices.offline_waiting(control.providers(), "new");
    drop(control);
    let items = open(root).notices.snapshot();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].title, "Waiting for input");
}

#[test]
fn persisted_digest_survives_process_exit() {
    const ROOT: &str = "CCPANES_ISOLATED_NOTICE_TEST_ROOT";
    if let Some(root) = std::env::var_os(ROOT) {
        let control = open(Path::new(&root));
        ask(&DaemonNotifier(control.clone()));
        control.notices.offline_exit(control.providers(), "child");
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(std::thread::current().name().unwrap())
        .current_dir(root.path())
        .env(ROOT, root.path())
        .env("CCPANES_CONFIG_DIR", root.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let control = open(root.path());
    assert_eq!(control.notices.snapshot().len(), 2);
    let frame = queued_frame(&control, 1);
    assert!(frame.contains("Workflow approval needed"));
    control.notices.written(1, &frame, control.providers());
    drop(control);
    assert!(open(root.path()).notices.snapshot().is_empty());
}
