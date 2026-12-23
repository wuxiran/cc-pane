use super::*;
#[test]
fn issue64_thread_exhaustion_is_an_error_and_drops_task_resources() {
    let owned = std::sync::Arc::new(());
    let task_owned = owned.clone();
    fail_next_spawn();
    let failure = spawn_named("fixture", move || drop(task_owned)).unwrap_err();
    assert_eq!(failure.kind(), io::ErrorKind::WouldBlock);
    assert_eq!(std::sync::Arc::strong_count(&owned), 1);
    // No real resource exhaustion and no globally persistent test fault.
    assert_eq!(
        spawn_named("after-fixture", || 42).unwrap().join().unwrap(),
        42
    );
}
