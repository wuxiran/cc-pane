use super::*;
use std::process::Command;

#[test]
fn parse_git_progress_cases() {
    let cases = [
        (
            "Receiving objects:  45% (123/274)",
            "receiving objects",
            Some(45),
        ),
        // 已完成阶段
        (
            "Resolving deltas: 100% (10/10), done.",
            "resolving deltas",
            Some(100),
        ),
        // 无冒号回落 cloning
        ("Cloning into 'repo'...", "cloning", None),
        // 无百分比只保留阶段
        ("remote: Enumerating objects, done.", "remote", None),
        // 空行回落 cloning
        ("", "cloning", None),
    ];
    for (line, phase, percent) in cases {
        let progress = parse_git_progress(line);
        assert_eq!(progress.phase, phase, "line: {line:?}");
        assert_eq!(progress.percent, percent, "line: {line:?}");
        assert_eq!(progress.message, line);
    }
}

#[test]
fn git_clone_request_deserializes_camel_case_with_optional_credentials() {
    let request: GitCloneRequest = serde_json::from_str(
        r#"{
                "url": "https://example.com/repo.git",
                "targetDir": "D:/projects",
                "folderName": "repo",
                "shallow": true
            }"#,
    )
    .unwrap();
    assert_eq!(request.url, "https://example.com/repo.git");
    assert_eq!(request.target_dir, "D:/projects");
    assert_eq!(request.folder_name, "repo");
    assert!(request.shallow);
    assert_eq!(request.username, None);
    assert_eq!(request.password, None);
}

#[test]
fn run_git_command_rejects_missing_path() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("does-not-exist");
    let result = run_git_command(&missing.to_string_lossy(), &["status"]);
    assert!(result.is_err());
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("Path does not exist"));
}

#[tokio::test]
async fn get_git_file_statuses_returns_empty_for_non_repo() {
    let temp = tempfile::tempdir().unwrap();
    let map = get_git_file_statuses(temp.path().to_string_lossy().to_string())
        .await
        .unwrap();
    assert!(map.is_empty());
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .expect("git must be available for this test");
    assert!(status.success(), "git {:?} failed", args);
}

#[tokio::test]
async fn get_git_file_statuses_maps_porcelain_codes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "test"]);

    std::fs::write(root.join("tracked.txt"), "v1").unwrap();
    git(root, &["add", "tracked.txt"]);
    git(root, &["commit", "-q", "-m", "init"]);

    std::fs::write(root.join("tracked.txt"), "v2").unwrap();
    std::fs::write(root.join("untracked.txt"), "new").unwrap();
    std::fs::write(root.join("staged.txt"), "staged").unwrap();
    git(root, &["add", "staged.txt"]);

    let map = get_git_file_statuses(root.to_string_lossy().to_string())
        .await
        .unwrap();
    let status_of = |name: &str| {
        map.iter()
            .find(|(path, _)| Path::new(path).file_name().and_then(|n| n.to_str()) == Some(name))
            .map(|(_, status)| status.as_str())
    };
    assert_eq!(status_of("tracked.txt"), Some("modified"));
    assert_eq!(status_of("untracked.txt"), Some("untracked"));
    assert_eq!(status_of("staged.txt"), Some("added"));
}

#[tokio::test]
async fn get_git_ignored_paths_returns_gitignored_entries() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "test"]);

    std::fs::write(root.join(".gitignore"), "ignored.log\n").unwrap();
    std::fs::write(root.join("ignored.log"), "x").unwrap();
    std::fs::write(root.join("kept.txt"), "y").unwrap();

    let ignored = get_git_ignored_paths(root.to_string_lossy().to_string())
        .await
        .unwrap();
    let names: Vec<_> = ignored
        .iter()
        .filter_map(|p| Path::new(p).file_name().and_then(|n| n.to_str()))
        .collect();
    assert!(names.contains(&"ignored.log"), "names = {names:?}");
    assert!(!names.contains(&"kept.txt"), "names = {names:?}");
}

#[tokio::test]
async fn git_read_commands_share_core_compatibility_contract() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("missing").to_string_lossy().to_string();
    assert_eq!(get_git_branch(missing.clone()).await.unwrap(), None);
    assert_eq!(get_git_status(missing.clone()).await.unwrap(), None);
    let info = get_git_repo_info(missing).await.unwrap();
    assert_eq!(info.state, crate::models::GitRepoState::PathNotFound);
}

#[tokio::test]
async fn git_c2_commands_cover_log_files_branches_and_diff() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "test"]);
    std::fs::write(root.join("tracked.txt"), "v1\n").unwrap();
    git(root, &["add", "tracked.txt"]);
    git(root, &["commit", "-q", "-m", "initial"]);
    git(root, &["branch", "local-only"]);
    std::fs::write(root.join("tracked.txt"), "v2\n").unwrap();

    let path = root.to_string_lossy().to_string();
    let log = get_git_log(
        path.clone(),
        crate::models::GitLogQuery {
            limit: 1,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(log.commits.len(), 1);
    assert!(!log.has_more);

    let branches = get_git_local_branches(path.clone()).await.unwrap();
    assert!(branches.iter().any(|branch| branch == "local-only"));

    let changed = get_git_changed_files(path.clone()).await.unwrap();
    assert_eq!(changed.len(), 1);
    let diff = get_git_diff(
        path.clone(),
        crate::models::GitDiffSpec::WorktreeVsHead {
            file: changed[0].clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(diff.stats.changes, 1);

    let commit_files = list_git_commit_files(path, log.commits[0].hash.clone(), None)
        .await
        .unwrap();
    assert_eq!(commit_files.len(), 1);
    assert_eq!(commit_files[0].new_mode.as_deref(), Some("100644"));
}
