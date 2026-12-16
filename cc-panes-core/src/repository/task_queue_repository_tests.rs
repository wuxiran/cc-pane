use super::*;

fn repository() -> TaskQueueRepository {
    TaskQueueRepository::new(Arc::new(Database::new_fallback().expect("database")))
}

#[test]
fn repository_round_trip_and_stale_token_are_safe() {
    let repo = repository();
    let snapshot = repo
        .add_item("pty", &TaskQueueItemDraft::new("hello", vec![]).unwrap(), 1)
        .unwrap();
    let runtime = repo.runtime().unwrap();
    let claim = repo
        .claim_next("pty", runtime.dispatch_generation, 2)
        .unwrap()
        .unwrap();
    assert_eq!(claim.item.id, snapshot.items[0].id);
    assert!(!repo
        .complete_claim("pty", &claim.item.id, "stale", 3)
        .unwrap());
    assert!(repo
        .complete_claim("pty", &claim.item.id, &claim.token, 4)
        .unwrap());
    assert!(repo.snapshot("pty").unwrap().items.is_empty());
}
