use super::*;

#[test]
fn hostile_session_ids_never_get_a_lease() {
    assert!(lease_path(Path::new("/data"), "../x").is_none());
    assert!(lease_path(Path::new("/data"), "").is_none());
    assert!(lease_path(Path::new("/data"), "ok-1_a").is_some());
}
