use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[test]
fn unset_gate_allows_and_set_gate_is_consulted_each_time() {
    let gate = BackgroundWriteGate::default();
    assert!(gate.allows_writes());
    assert!(gate.try_write().is_some());
    let open = Arc::new(AtomicBool::new(false));
    let flag = open.clone();
    gate.set(move || {
        flag.load(Ordering::SeqCst)
            .then(BackgroundWritePermit::unrestricted)
    });
    assert!(!gate.allows_writes());
    open.store(true, Ordering::SeqCst);
    assert!(gate.allows_writes());
}

#[test]
fn permit_holds_the_host_token_until_dropped() {
    struct Token(Arc<AtomicUsize>);
    impl Drop for Token {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
    let live = Arc::new(AtomicUsize::new(0));
    let gate = BackgroundWriteGate::default();
    let counter = live.clone();
    gate.set(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        Some(BackgroundWritePermit::holding(Token(counter.clone())))
    });
    let permit = gate.try_write().expect("permit");
    assert_eq!(live.load(Ordering::SeqCst), 1);
    drop(permit);
    assert_eq!(live.load(Ordering::SeqCst), 0);
}
