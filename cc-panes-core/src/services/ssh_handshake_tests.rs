use super::*;
#[test]
fn advances_nonblocking_handshake_and_bounds_a_silent_peer() {
    let mut attempts = 0;
    retry(
        || {
            attempts += 1;
            if attempts < 3 {
                Err(Error::from_errno(AGAIN))
            } else {
                Ok(())
            }
        },
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(attempts, 3);
    let error = retry(|| Err(Error::from_errno(AGAIN)), Duration::ZERO).unwrap_err();
    assert!(error.to_string().contains("timed out"));
}
#[test]
fn does_not_retry_protocol_failure() {
    let mut attempts = 0;
    assert!(retry(
        || {
            attempts += 1;
            Err(Error::from_errno(ErrorCode::Session(-1)))
        },
        Duration::from_secs(1)
    )
    .is_err());
    assert_eq!(attempts, 1);
}
