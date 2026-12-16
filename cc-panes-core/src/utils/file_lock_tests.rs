use super::*;

#[test]
fn dropping_the_owner_releases_a_lock_whose_descriptor_was_inherited() {
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.path().join("owner.lock"))
            .unwrap()
    };
    let file = open();
    // A duplicate shares the open file description, as a forked child does.
    let inherited = file.try_clone().unwrap();
    let owner = FileLock::try_acquire(file).unwrap();
    assert!(matches!(
        FileLock::try_acquire(open()),
        Err(TryLockError::WouldBlock)
    ));
    drop(owner);
    FileLock::try_acquire(open()).unwrap();
    drop(inherited);
}
