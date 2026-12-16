use super::*;

#[test]
fn writes_and_replaces_without_partial_content() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    write_atomic(&path, b"{\"value\":1}").unwrap();
    write_atomic(&path, b"{\"value\":2}").unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "{\"value\":2}");
}

#[test]
fn does_not_replace_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("theme.json");
    fs::write(&path, b"user").unwrap();
    assert!(!write_atomic_if_absent(&path, b"ccpanes").unwrap());
    assert_eq!(fs::read_to_string(path).unwrap(), "user");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn writes_private_files_on_unix() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("provider.json");
    write_atomic(&path, b"secret").unwrap();
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[cfg(windows)]
#[test]
fn failed_replace_preserves_existing_windows_file() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, b"old").unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();

    assert!(write_atomic(&path, b"new").is_err());
    drop(lock);
    assert_eq!(fs::read_to_string(path).unwrap(), "old");
}
