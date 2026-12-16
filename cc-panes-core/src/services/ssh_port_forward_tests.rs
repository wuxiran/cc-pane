use super::bind_loopback;

#[test]
fn bind_loopback_prefers_the_requested_port_when_free() {
    let probe = bind_loopback(None).unwrap();
    let free = probe.local_addr().unwrap().port();
    drop(probe);
    let listener = bind_loopback(Some(free)).unwrap();
    assert_eq!(listener.local_addr().unwrap().port(), free);
    assert!(listener.local_addr().unwrap().ip().is_loopback());
}

#[test]
fn bind_loopback_falls_back_when_the_port_is_taken() {
    let taken = bind_loopback(None).unwrap();
    let port = taken.local_addr().unwrap().port();
    let listener = bind_loopback(Some(port)).unwrap();
    assert_ne!(listener.local_addr().unwrap().port(), port);
    assert_ne!(listener.local_addr().unwrap().port(), 0);
}

#[test]
fn bind_loopback_treats_zero_as_any_port() {
    let listener = bind_loopback(Some(0)).unwrap();
    assert_ne!(listener.local_addr().unwrap().port(), 0);
}
