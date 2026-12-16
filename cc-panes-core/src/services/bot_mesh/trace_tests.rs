use super::*;

#[test]
fn hops_limit() {
    assert!(check_hops(0).is_ok());
    assert!(check_hops(MAX_HOPS).is_ok());
    assert_eq!(
        check_hops(MAX_HOPS + 1).unwrap_err().code(),
        Some("MESH_HOPS_EXCEEDED")
    );
}

#[test]
fn same_trace_same_bot_is_a_loop() {
    let guard = TraceGuard::default();
    guard.enter("t1", "a").unwrap();
    guard.enter("t1", "b").unwrap();
    guard.enter("t2", "a").unwrap();
    assert_eq!(
        guard.enter("t1", "a").unwrap_err().code(),
        Some("MESH_LOOP_DETECTED")
    );
    guard.forget("t1", "a");
    guard.enter("t1", "a").unwrap();
    guard.mark("t1", "a");
}

#[test]
fn capacity_is_bounded() {
    let guard = TraceGuard::default();
    for i in 0..(SEEN_CAPACITY + 50) {
        guard.enter(&format!("t{i}"), "a").unwrap();
    }
    assert!(guard.len() <= SEEN_CAPACITY);
}

#[test]
fn trace_id_validation() {
    assert!(valid_trace_id(&new_trace_id()));
    assert!(!valid_trace_id(""));
    assert!(!valid_trace_id("a b"));
    assert!(!valid_trace_id(&"x".repeat(81)));
}
