use super::*;

#[test]
fn reports_a_change_once_and_ignores_a_vanished_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.json");
    std::fs::write(&path, "a").expect("write");
    let follower = DiskFollower::new(path.clone(), Duration::ZERO);
    assert!(!follower.changed_since_last_look(), "unchanged");
    std::fs::write(&path, "abc").expect("rewrite");
    assert!(follower.changed_since_last_look(), "length changed");
    assert!(!follower.changed_since_last_look(), "reported once");
    std::fs::remove_file(&path).expect("remove");
    assert!(
        !follower.changed_since_last_look(),
        "a vanished file is not a change"
    );
}

#[test]
fn checks_are_throttled() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.json");
    std::fs::write(&path, "a").expect("write");
    let follower = DiskFollower::new(path.clone(), Duration::from_secs(3600));
    std::fs::write(&path, "abc").expect("rewrite");
    assert!(
        !follower.changed_since_last_look(),
        "inside the interval the disk is not consulted"
    );
}
