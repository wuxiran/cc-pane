use super::*;
use std::fs;

#[test]
fn restores_only_the_matching_edit_and_retains_later_changes() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("example.txt");
    fs::write(&file, "after").unwrap();
    undo_agent_text_edit(root.path(), "example.txt", Some("before"), "after").unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "before");
    fs::write(&file, "later").unwrap();
    assert!(undo_agent_text_edit(root.path(), "example.txt", Some("before"), "after").is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "later");
}

#[test]
fn rejects_escape_missing_file_and_oversized_content() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let outside = other.path().join("outside.txt");
    fs::write(&outside, "after").unwrap();
    for path in [
        outside.to_str().unwrap(),
        "../outside.txt",
        ".git/config",
        "missing",
    ] {
        assert!(undo_agent_text_edit(root.path(), path, Some("before"), "after").is_err());
    }
    assert!(undo_agent_text_edit(
        root.path(),
        "x",
        Some(&"x".repeat(MAX_AGENT_EDIT_BYTES + 1)),
        "after"
    )
    .is_err());
    assert_eq!(fs::read_to_string(outside).unwrap(), "after");
}

#[cfg(unix)]
#[test]
fn rejects_leaf_and_parent_symlinks_and_preserves_permissions() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let outside = other.path().join("outside.txt");
    fs::write(&outside, "after").unwrap();
    symlink(&outside, root.path().join("link")).unwrap();
    symlink(other.path(), root.path().join("dir")).unwrap();
    for path in ["link", "dir/outside.txt"] {
        assert!(undo_agent_text_edit(root.path(), path, Some("before"), "after").is_err());
        assert!(undo_agent_text_edit(root.path(), path, None, "after").is_err());
    }
    assert_eq!(fs::read_to_string(outside).unwrap(), "after");
    let file = root.path().join("script");
    fs::write(&file, "after").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
    undo_agent_text_edit(root.path(), "script", Some("before"), "after").unwrap();
    assert_eq!(
        fs::metadata(file).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[test]
fn new_file_undo_removes_only_the_matching_file_and_preserves_later_edits() {
    let root = tempfile::tempdir().unwrap();
    let created = root.path().join("created.txt");
    let unrelated = root.path().join("unrelated.txt");
    fs::write(&created, "after").unwrap();
    fs::write(&unrelated, "after").unwrap();
    undo_agent_text_edit(root.path(), "created.txt", None, "after").unwrap();
    assert!(!created.exists());
    assert_eq!(fs::read_to_string(&unrelated).unwrap(), "after");
    fs::write(&created, "later").unwrap();
    assert!(undo_agent_text_edit(root.path(), "created.txt", None, "after").is_err());
    assert_eq!(fs::read_to_string(&created).unwrap(), "later");
    assert_eq!(fs::read_to_string(&unrelated).unwrap(), "after");
}

#[test]
fn empty_original_and_nonexistent_original_are_distinct() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("file.txt");
    fs::write(&file, "after").unwrap();
    undo_agent_text_edit(root.path(), "file.txt", Some(""), "after").unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "");
    undo_agent_text_edit(root.path(), "file.txt", None, "").unwrap();
    assert!(!file.exists());
}
