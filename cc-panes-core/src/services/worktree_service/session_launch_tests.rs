use super::*;

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("root.txt"), "root").unwrap();
    git(&repo, &["add", "."]);
    git(
        &repo,
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "root",
        ],
    );
    git(&repo, &["branch", "before-project"]);
    std::fs::create_dir_all(repo.join("packages/app with space")).unwrap();
    std::fs::write(repo.join("packages/app with space/file.txt"), "project").unwrap();
    git(&repo, &["add", "."]);
    git(
        &repo,
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "project",
        ],
    );
    (dir, repo)
}

#[test]
fn session_launch_preserves_nested_cwd_in_new_worktree() {
    let (_guard, repo) = fixture();
    let source = repo.join("packages/app with space");
    std::fs::write(source.join("file.txt"), "dirty original").unwrap();
    let cwd = WorktreeService::new()
        .prepare_session_worktree(
            source.to_str().unwrap(),
            "task",
            "cc/task",
            Some("refs/heads/main"),
        )
        .unwrap();
    assert!(Path::new(&cwd).ends_with("packages/app with space"));
    assert_eq!(
        std::fs::read_to_string(Path::new(&cwd).join("file.txt")).unwrap(),
        "project"
    );
    assert_eq!(
        std::fs::read_to_string(source.join("file.txt")).unwrap(),
        "dirty original"
    );
    assert_eq!(git(&repo, &["branch", "--show-current"]), "main");
}

#[test]
fn missing_project_in_base_fails_before_creating_worktree() {
    let (guard, repo) = fixture();
    let source = repo.join("packages/app with space");
    let error = WorktreeService::new()
        .prepare_session_worktree(
            source.to_str().unwrap(),
            "task",
            "cc/task",
            Some("before-project"),
        )
        .unwrap_err();
    assert!(error.contains("does not exist in the selected base"));
    assert!(!guard.path().join("repo-worktrees").exists());
    assert!(git(&repo, &["branch", "--list", "cc/task"]).is_empty());
}
