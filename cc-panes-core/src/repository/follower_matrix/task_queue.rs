use super::{desktop_moves_past_window, follower, on_both};
use crate::models::task_queue::*;
use crate::repository::TaskQueueRepository;

fn draft(text: &str) -> TaskQueueItemDraft {
    TaskQueueItemDraft::new(text, vec![]).unwrap()
}

#[test]
fn task_queue_repository_matrix() {
    on_both(|side| {
        let l = side.label;
        let repo = TaskQueueRepository::new(side.db.clone());
        let runtime = repo.runtime().unwrap();
        let toggled = repo.set_global_enabled(!runtime.enabled, 1).unwrap();
        assert_eq!(toggled.enabled, !runtime.enabled, "{l}");
        let runtime = repo.set_global_enabled(true, 2).unwrap();
        assert!(runtime.dispatch_generation > toggled.dispatch_generation - 1);

        assert!(repo.snapshot("pty").unwrap().items.is_empty(), "{l}");
        repo.add_item("pty", &draft("one"), 3).unwrap();
        repo.add_item("pty", &draft("two"), 4).unwrap();
        let snap = repo.add_item("pty", &draft("three"), 5).unwrap();
        assert_eq!(snap.items.len(), 3, "{l}");
        let snap = repo.delete_item("pty", &snap.items[2].id, 6).unwrap();
        assert_eq!(snap.items.len(), 2, "{l}");
        assert_eq!(
            repo.delete_item("pty", "missing", 6).unwrap_err().code(),
            Some("QUEUE_ITEM_NOT_FOUND")
        );
        let snap = repo
            .update_control(
                "pty",
                &TaskQueueControlPatch {
                    paused: Some(false),
                    unattended: Some(true),
                },
                7,
            )
            .unwrap();
        assert!(snap.unattended, "{l}");
        repo.set_runtime_status("pty", TaskQueueState::Running, None, 8)
            .unwrap();
        assert_eq!(repo.active_session_ids().unwrap(), ["pty"], "{l}");

        // Claim -> stale token refused -> complete.
        let claim = repo
            .claim_next("pty", runtime.dispatch_generation, 9)
            .unwrap()
            .unwrap();
        assert!(
            repo.claim_next("pty", runtime.dispatch_generation, 9)
                .unwrap()
                .is_none(),
            "{l}: second claim while one is active"
        );
        assert!(!repo
            .complete_claim("pty", &claim.item.id, "stale", 10)
            .unwrap());
        assert!(
            repo.complete_claim("pty", &claim.item.id, &claim.token, 10)
                .unwrap(),
            "{l}"
        );

        // Claim -> return to queue -> claim -> fail -> retry.
        let claim = repo
            .claim_next("pty", runtime.dispatch_generation, 11)
            .unwrap()
            .unwrap();
        assert!(repo
            .return_claim_to_queue("pty", &claim.item.id, &claim.token, 12)
            .unwrap());
        let claim = repo
            .claim_next("pty", runtime.dispatch_generation, 13)
            .unwrap()
            .unwrap();
        assert!(
            repo.fail_claim("pty", &claim.item.id, &claim.token, "E", "boom", 14)
                .unwrap(),
            "{l}"
        );
        let snap = repo.retry_item("pty", &claim.item.id, 15).unwrap();
        assert_eq!(snap.items[0].state, QueueItemState::Queued, "{l}");

        // Claim -> delivery unknown; claim -> crash -> recover.
        let claim = repo
            .claim_next("pty", runtime.dispatch_generation, 16)
            .unwrap()
            .unwrap();
        assert!(repo
            .mark_delivery_unknown("pty", &claim.item.id, &claim.token, "lost", 17)
            .unwrap());
        repo.retry_item("pty", &claim.item.id, 18).unwrap();
        repo.claim_next("pty", runtime.dispatch_generation, 19)
            .unwrap()
            .unwrap();
        assert_eq!(repo.recover_inflight(20).unwrap(), 1, "{l}");
        assert_eq!(
            repo.snapshot("pty").unwrap().items[0].state,
            QueueItemState::DeliveryUnknown,
            "{l}"
        );

        // Permission decisions.
        let first = repo
            .record_permission_decision("pty", "tool-1", "fp", 21)
            .unwrap();
        assert_eq!(first.status, PermissionDecisionStatus::Inserted, "{l}");
        let again = repo
            .record_permission_decision("pty", "tool-1", "fp", 22)
            .unwrap();
        assert_eq!(again.status, PermissionDecisionStatus::Existing, "{l}");
        let mismatch = repo
            .record_permission_decision("pty", "tool-1", "other", 22)
            .unwrap();
        assert_eq!(
            mismatch.status,
            PermissionDecisionStatus::FingerprintMismatch
        );
        assert!(
            repo.record_permission_decision_if_eligible("pty", "tool-2", "fp", 23)
                .unwrap()
                .is_some(),
            "{l}: unattended queue with items is eligible"
        );
        assert!(repo
            .record_permission_decision_if_eligible("idle", "tool-3", "fp", 23)
            .unwrap()
            .is_none());

        let snap = repo.clear_queue("pty", 24).unwrap();
        assert!(snap.items.is_empty(), "{l}");
        let on_disk = TaskQueueRepository::new(side.desktop.clone());
        assert!(on_disk.snapshot("pty").unwrap().unattended, "{l}");
        assert!(on_disk.active_session_ids().unwrap().is_empty(), "{l}");
    });
}

#[test]
fn follower_task_queue_write_outside_the_window_writes_nothing() {
    let side = follower();
    desktop_moves_past_window(&side);
    let repo = TaskQueueRepository::new(side.db.clone());
    let error = repo.add_item("pty", &draft("one"), 1).unwrap_err();
    assert!(
        error.to_string().contains("DB_SCHEMA_OUT_OF_WINDOW"),
        "{error}"
    );
    let on_disk = TaskQueueRepository::new(side.desktop.clone());
    assert!(on_disk.active_session_ids().unwrap().is_empty());
}
