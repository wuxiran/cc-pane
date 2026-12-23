use super::*;

fn machine() -> Arc<StateMachine> {
    Arc::new(StateMachine::new())
}

#[test]
fn later_observer_reuses_the_snapshot_even_if_the_slot_changes() {
    let a = machine();
    let slot: StateMachineSlot = Arc::new(Mutex::new(Some(a.clone())));
    let shared = ChunkStateMachine::new(slot.clone());

    let first = shared.begin_chunk().expect("slot holds A");
    *slot.lock().unwrap() = Some(machine());
    let second = shared.take_for_chunk().expect("snapshot holds A");

    assert!(Arc::ptr_eq(&first, &a));
    assert!(Arc::ptr_eq(&second, &a));
}

#[test]
fn snapshot_is_released_after_the_chunk() {
    let a = machine();
    let slot: StateMachineSlot = Arc::new(Mutex::new(Some(a.clone())));
    let shared = ChunkStateMachine::new(slot.clone());

    shared.begin_chunk();
    shared.take_for_chunk();
    // 取走后格子已空：不再持有 A。
    assert_eq!(Arc::strong_count(&a), 2); // a + slot
    *slot.lock().unwrap() = None;
    assert!(shared.take_for_chunk().is_none());
}

#[test]
fn end_chunk_clears_an_untaken_snapshot() {
    let a = machine();
    let slot: StateMachineSlot = Arc::new(Mutex::new(Some(a.clone())));
    let shared = ChunkStateMachine::new(slot.clone());

    shared.begin_chunk();
    shared.end_chunk();
    assert_eq!(Arc::strong_count(&a), 2); // a + slot
    *slot.lock().unwrap() = None;
    assert!(shared.take_for_chunk().is_none());
}

#[test]
fn begin_chunk_rereads_the_slot_instead_of_reusing_a_leftover() {
    let a = machine();
    let b = machine();
    let slot: StateMachineSlot = Arc::new(Mutex::new(Some(a)));
    let shared = ChunkStateMachine::new(slot.clone());

    shared.begin_chunk();
    *slot.lock().unwrap() = Some(b.clone());
    let fresh = shared.begin_chunk().expect("slot holds B");
    assert!(Arc::ptr_eq(&fresh, &b));
}
