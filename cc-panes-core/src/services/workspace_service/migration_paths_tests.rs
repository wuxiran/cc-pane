use super::*;

#[test]
fn relative_path_preserves_case_and_cross_form_suffixes() {
    for (project, root, expected) in [
        (r"c:\repo\Backend", r"C:\Repo", Some("Backend")),
        ("/mnt/c/repo/Äpp", r"C:\Repo", Some("Äpp")),
        (
            r"\\wsl.localhost\Ubuntu\home\user\repo",
            r"\\wsl.localhost\Ubuntu\home\User",
            None,
        ),
        ("/repo-other/app", "/repo", None),
        ("C:/Repo/../other", "C:/Repo", None),
        ("/repo/app", "/", Some("repo/app")),
        (r"c:\repo", r"C:\Repo", Some("")),
    ] {
        assert_eq!(relative_project_path(project, root).as_deref(), expected);
    }
}

#[test]
fn target_guard_resolves_parent_components_and_missing_suffix() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let sibling = dir.path().join("sibling");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::create_dir_all(&sibling).unwrap();
    assert!(ensure_separate_target(&source, &sibling.join("../source/new/deep")).is_err());
    assert!(ensure_separate_target(&source, &sibling.join("new")).is_ok());
}

#[cfg(unix)]
#[test]
fn target_guard_resolves_symlink_ancestors() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let alias = dir.path().join("alias");
    std::fs::create_dir_all(&source).unwrap();
    std::os::unix::fs::symlink(&source, &alias).unwrap();
    assert!(ensure_separate_target(&source, &alias.join("new/deep")).is_err());
    assert!(ensure_separate_target(&source, &alias).is_err());
    assert!(!source.join("new").exists());
}
