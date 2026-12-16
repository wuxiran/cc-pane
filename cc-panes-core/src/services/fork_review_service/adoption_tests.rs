use super::*;
#[test]
fn refresh_failure_after_publication_is_success_with_an_explicit_warning() {
    let result = published_result(vec!["changed.txt".into()], Err("repository moved".into()));
    assert_eq!(result.applied_paths, ["changed.txt"]);
    assert!(result.revision.is_empty());
    assert!(result.refresh_warning.unwrap().contains("repository moved"));
}

#[test]
fn subdirectories_of_one_parent_repository_share_the_adoption_lock() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    fs::create_dir_all(root.join("sub")).unwrap();
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .arg(&root)
        .status()
        .unwrap()
        .success());
    let a = ForkReviewService::new(dir.path().join("data"));
    let b = ForkReviewService::new(dir.path().join("data"));
    let guard = a.apply_lock(root.to_str().unwrap()).unwrap();
    assert_eq!(
        b.apply_lock(root.join("sub").to_str().unwrap())
            .unwrap_err()
            .code(),
        Some("FORK_APPLY_BUSY")
    );
    drop(guard);
    assert!(b.apply_lock(root.join("sub").to_str().unwrap()).is_ok());
}
