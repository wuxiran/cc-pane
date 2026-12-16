use super::*;

#[test]
fn thread_creation_failure_is_a_command_error_not_a_panic() {
    crate::pty::thread::fail_next_spawn();
    let receiver = background("fixture", || Ok(7));
    let error = receive(receiver, Instant::now(), Duration::from_secs(1))
        .expect_err("spawn failure must surface as an error");
    assert!(error
        .to_string()
        .contains("injected thread creation failure"));
    // The next spawn is unaffected.
    let receiver = background("fixture", || Ok(7));
    assert_eq!(
        receive(receiver, Instant::now(), Duration::from_secs(1)).unwrap(),
        7
    );
}
