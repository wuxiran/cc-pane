use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};

#[test]
fn scratch_is_private_before_any_merge_contents_are_written() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("fork-reviews");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
    let scratch = Scratch::new(&directory).unwrap();
    for path in [&directory, &directory.join("scratch"), &scratch.0] {
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    fs::write(scratch.0.join("parent"), b"private source contents").unwrap();
    let path = scratch.0.clone();
    drop(scratch);
    assert!(!path.exists());
}

#[test]
fn scratch_rejects_symlinked_management_roots_without_touching_targets() {
    let temp = tempfile::tempdir().unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).unwrap();
    let directory = temp.path().join("fork-reviews");
    symlink(&outside, &directory).unwrap();
    assert!(Scratch::new(&directory).is_err());
    fs::remove_file(&directory).unwrap();
    fs::create_dir(&directory).unwrap();
    symlink(&outside, directory.join("scratch")).unwrap();
    assert!(Scratch::new(&directory).is_err());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    assert_eq!(
        fs::metadata(&outside).unwrap().permissions().mode() & 0o777,
        0o755
    );
}
