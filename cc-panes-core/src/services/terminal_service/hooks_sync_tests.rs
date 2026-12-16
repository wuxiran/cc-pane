use super::*;
use std::time::Instant;

#[test]
fn returns_sync_result_when_fast() {
    let result = run_hooks_sync_with_timeout(Duration::from_secs(1), || Ok(()));
    assert!(result.is_ok());
    assert_eq!(hooks_outcome(&result), HOOKS_OUTCOME_OK);
}

#[test]
fn propagates_sync_error() {
    let result = run_hooks_sync_with_timeout(Duration::from_secs(1), || Err("boom".to_string()));
    let err = result.as_ref().expect_err("sync error must propagate");
    assert_eq!(err.message(), "boom");
    assert_eq!(hooks_outcome(&result), HOOKS_OUTCOME_FAILED);
}

#[test]
fn times_out_without_waiting_for_slow_sync() {
    let started = Instant::now();
    let result = run_hooks_sync_with_timeout(Duration::from_millis(50), || {
        std::thread::sleep(Duration::from_secs(5));
        Ok(())
    });
    let elapsed = started.elapsed();
    let err = result.as_ref().expect_err("slow sync must time out");
    assert!(
        err.message().contains("timed out after 50ms"),
        "{}",
        err.message()
    );
    assert_eq!(hooks_outcome(&result), HOOKS_OUTCOME_FAILED);
    assert!(
        elapsed < Duration::from_secs(2),
        "launch must not block on a hung sync (elapsed {elapsed:?})"
    );
}

#[test]
fn panicking_sync_reports_disconnected() {
    let result = run_hooks_sync_with_timeout(Duration::from_secs(2), || {
        panic!("sync thread panicked");
    });
    let err = result.expect_err("panicked sync must fail");
    assert!(
        err.message().contains("without a result"),
        "{}",
        err.message()
    );
}
