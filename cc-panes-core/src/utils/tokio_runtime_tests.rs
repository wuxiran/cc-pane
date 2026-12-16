use super::*;

#[test]
fn default_when_unset_or_invalid() {
    assert_eq!(tokio_worker_threads(None), TOKIO_WORKERS_DEFAULT);
    assert_eq!(tokio_worker_threads(Some("")), TOKIO_WORKERS_DEFAULT);
    assert_eq!(tokio_worker_threads(Some("  ")), TOKIO_WORKERS_DEFAULT);
    assert_eq!(tokio_worker_threads(Some("abc")), TOKIO_WORKERS_DEFAULT);
    assert_eq!(tokio_worker_threads(Some("-3")), TOKIO_WORKERS_DEFAULT);
}

#[test]
fn clamps_into_range() {
    assert_eq!(tokio_worker_threads(Some("0")), TOKIO_WORKERS_MIN);
    assert_eq!(tokio_worker_threads(Some("1")), TOKIO_WORKERS_MIN);
    assert_eq!(tokio_worker_threads(Some("2")), 2);
    assert_eq!(tokio_worker_threads(Some(" 6 ")), 6);
    assert_eq!(tokio_worker_threads(Some("8")), 8);
    assert_eq!(tokio_worker_threads(Some("64")), TOKIO_WORKERS_MAX);
}
