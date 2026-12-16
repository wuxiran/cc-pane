use super::*;

#[test]
fn follower_memory_path_must_be_distinct_and_persistent() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("data.db");
    std::fs::write(&main, b"sample").unwrap();
    let hard = dir.path().join("hard.db");
    std::fs::hard_link(&main, &hard).unwrap();
    for path in [
        main.clone(),
        dir.path().join("missing/../data.db"),
        hard,
        dir.path().join("data.db-wal"),
        dir.path().join("data.db-shm"),
        dir.path().join("data.db-journal"),
        PathBuf::from("file::memory:?cache=shared"),
        PathBuf::from("FILE:alias"),
        PathBuf::from(":memory:"),
        PathBuf::new(),
    ] {
        assert!(check_memory_path(&path, &main).is_err(), "{path:?}");
    }
    #[cfg(unix)]
    {
        let symlink = dir.path().join("link.db");
        std::os::unix::fs::symlink(&main, &symlink).unwrap();
        assert!(check_memory_path(&symlink, &main).is_err());
    }
    let memory = dir.path().join("memory.db");
    assert!(check_memory_path(&memory, &main).is_ok());
    assert!(!memory.exists());
}

#[test]
fn read_only_memory_fallback_does_not_accept_direct_mutations() {
    let service = crate::services::MemoryService::empty_read_only().unwrap();
    assert!(service.delete("missing").is_err());
    assert!(service.stats(None, None).is_ok());
}
