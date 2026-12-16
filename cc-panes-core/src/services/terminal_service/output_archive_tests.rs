use super::*;

#[test]
fn issue64_archive_prunes_by_count_size_and_age_without_touching_checkpoints() {
    let dir = tempfile::tempdir().unwrap();
    for id in 0..5 {
        fs::write(dir.path().join(format!("{id}.output")), b"12345").unwrap();
    }
    fs::write(dir.path().join("keep.checkpoint.json"), b"keep").unwrap();
    prune(dir.path(), SystemTime::now(), 3, 10, MAX_AGE).unwrap();
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3); // two output + checkpoint
    prune(
        dir.path(),
        SystemTime::now() + MAX_AGE + Duration::from_secs(1),
        3,
        10,
        MAX_AGE,
    )
    .unwrap();
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn issue64_archive_bounds_utf8_and_rejects_path_traversal() {
    let body = bounded_body(&["old".into(), "好".repeat(100)], 11);
    assert!(body.len() <= 11);
    assert_eq!(String::from_utf8(body).unwrap(), "好好好\n");
    for id in ["../secrets", "..", "C:\\file", "s/id", ""] {
        assert!(safe_id(id).is_err());
    }
}

#[test]
fn issue64_archive_reads_only_tail_of_legacy_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.output");
    fs::write(
        &path,
        format!("{}\nfirst\nlast\n", "x".repeat(MAX_FILE_BYTES + 100)),
    )
    .unwrap();
    assert_eq!(read_file(&path, 1, None).unwrap().unwrap(), ["last"]);
}

#[test]
fn issue64_archive_write_failure_is_reported_and_leaves_previous_output() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(Some(dir.path().to_string_lossy().into_owned()));
    persist(&paths, "saved", &["stable".into()], Some(0)).unwrap();
    // A directory occupying a file path is a deterministic write failure on every OS.
    fs::create_dir(directory(&paths).join("blocked.output")).unwrap();
    assert!(persist(&paths, "blocked", &["lost".into()], Some(0)).is_err());
    assert_eq!(read(&paths, "saved", 0).unwrap().unwrap().lines, ["stable"]);
    assert!(read(&paths, "blocked", 0).is_err());
}

#[cfg(unix)]
#[test]
fn issue64_archive_rejects_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(Some(dir.path().to_string_lossy().into_owned()));
    fs::create_dir_all(directory(&paths)).unwrap();
    let outside = dir.path().join("outside");
    fs::write(&outside, "private").unwrap();
    std::os::unix::fs::symlink(&outside, directory(&paths).join("link.output")).unwrap();
    assert!(read(&paths, "link", 0).is_err());
    assert!(persist(&paths, "link", &["overwrite".into()], Some(0)).is_err());
    assert_eq!(fs::read_to_string(outside).unwrap(), "private");
}
