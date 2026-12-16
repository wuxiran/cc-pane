use super::*;

// ---------- paths_equivalent ----------

#[test]
fn paths_equal_equivalent_forms() {
    for (a, b) in [
        // 分隔符归一
        ("D:/proj/app", "D:\\proj\\app"),
        // 忽略结尾斜杠
        ("D:/proj/app/", "D:/proj/app"),
        // 盘符路径大小写不敏感
        ("d:/Proj/App", "D:/proj/app"),
    ] {
        assert!(paths_equivalent(a, b), "{a} vs {b}");
    }
    assert!(!paths_equivalent("D:/proj/a", "D:/proj/b"));
}

#[cfg(not(windows))]
#[test]
fn paths_equal_case_sensitive_on_unix() {
    assert!(!paths_equivalent("/proj/App", "/proj/app"));
}

// ---------- parse_worktree_list ----------

#[test]
fn parse_multiple_worktrees_with_main_flag() {
    let output = "worktree D:/proj/app\n\
                      HEAD 1234567890abcdef\n\
                      branch refs/heads/main\n\
                      \n\
                      worktree D:/proj/app-worktrees/feat\n\
                      HEAD abcdef1234567890\n\
                      branch refs/heads/feature-x\n\
                      \n";
    let svc = WorktreeService::new();
    let list = svc
        .parse_worktree_list(output, "D:\\proj\\app")
        .expect("parse should succeed");

    assert_eq!(list.len(), 2);
    assert!(list[0].is_main);
    assert_eq!(list[0].branch, "main");
    assert_eq!(list[0].commit, "1234567");
    assert!(!list[1].is_main);
    assert_eq!(list[1].branch, "feature-x");
    assert_eq!(list[1].path, "D:/proj/app-worktrees/feat");
}

#[test]
fn parse_strips_refs_heads_prefix() {
    let output = "worktree /repo\nHEAD aaaaaaaabbbbbbbb\nbranch refs/heads/fix/bug-1\n\n";
    let svc = WorktreeService::new();
    let list = svc.parse_worktree_list(output, "/repo").unwrap();
    assert_eq!(list[0].branch, "fix/bug-1");
}

#[test]
fn parse_detached_head_has_empty_branch() {
    let output = "worktree /repo/wt\nHEAD 9999999888888888\ndetached\n\n";
    let svc = WorktreeService::new();
    let list = svc.parse_worktree_list(output, "/repo").unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].branch, "");
    assert!(!list[0].is_main);
}

#[test]
fn parse_last_entry_without_trailing_blank_line() {
    let output = "worktree /repo\nHEAD 1234567890abcdef\nbranch refs/heads/main";
    let svc = WorktreeService::new();
    let list = svc.parse_worktree_list(output, "/repo").unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].is_main);
    assert_eq!(list[0].commit, "1234567");
}

#[test]
fn parse_empty_output_returns_empty_list() {
    let svc = WorktreeService::new();
    let list = svc.parse_worktree_list("", "/repo").unwrap();
    assert!(list.is_empty());
}

// ---------- is_git_repo / 输入校验 ----------

#[test]
fn is_git_repo_false_for_plain_dir() {
    let dir = tempfile::tempdir().unwrap();
    let svc = WorktreeService::new();
    assert!(!svc.is_git_repo(dir.path().to_str().unwrap()));
}

#[test]
fn is_git_repo_true_for_repository_discovered_by_git() {
    let dir = tempfile::tempdir().unwrap();
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    let svc = WorktreeService::new();
    assert!(svc.is_git_repo(dir.path().to_str().unwrap()));
}

#[test]
fn list_worktrees_rejects_non_git_dir() {
    let dir = tempfile::tempdir().unwrap();
    let svc = WorktreeService::new();
    let err = svc
        .list_worktrees(dir.path().to_str().unwrap())
        .unwrap_err();
    assert_eq!(err, "Not a Git repository");
}

#[test]
fn add_worktree_rejects_traversal_name_before_touching_fs() {
    // 名称校验在 is_git_repo 检查之前，非法名称应直接被拒
    let dir = tempfile::tempdir().unwrap();
    let svc = WorktreeService::new();
    for bad in ["../escape", "a/b", "a\\b", "", "   "] {
        assert!(
            svc.add_worktree(dir.path().to_str().unwrap(), bad, None)
                .is_err(),
            "name {:?} should be rejected",
            bad
        );
    }
}

#[test]
fn add_worktree_rejects_non_git_dir() {
    let dir = tempfile::tempdir().unwrap();
    let svc = WorktreeService::new();
    let err = svc
        .add_worktree(dir.path().to_str().unwrap(), "wt1", None)
        .unwrap_err();
    assert_eq!(err, "Not a Git repository");
}

#[test]
fn remove_worktree_rejects_non_git_dir() {
    let dir = tempfile::tempdir().unwrap();
    let svc = WorktreeService::new();
    let err = svc
        .remove_worktree(dir.path().to_str().unwrap(), "whatever")
        .unwrap_err();
    assert_eq!(err, "Not a Git repository");
}

#[test]
fn worktree_operations_resolve_repository_root_from_subdirectory() {
    let Some((_guard, repo)) = init_git_repo() else {
        eprintln!("git unavailable, skipping integration test");
        return;
    };
    let nested = PathBuf::from(&repo).join("nested");
    std::fs::create_dir(&nested).unwrap();
    let service = WorktreeService::new();

    assert!(service.is_git_repo(nested.to_string_lossy().as_ref()));
    let created = service
        .add_worktree(
            nested.to_string_lossy().as_ref(),
            "from-subdir",
            Some("from-subdir"),
        )
        .unwrap();
    assert!(Path::new(&created).exists());

    let listed = service
        .list_worktrees(nested.to_string_lossy().as_ref())
        .unwrap();
    assert!(listed.iter().any(|worktree| worktree.is_main));
    assert!(listed
        .iter()
        .any(|worktree| paths_equivalent(&worktree.path, &created)));

    service
        .remove_worktree(nested.to_string_lossy().as_ref(), &created)
        .unwrap();
    assert!(!Path::new(&created).exists());
}

#[cfg(unix)]
#[test]
fn add_worktree_rejects_symlinked_worktree_container() {
    use std::os::unix::fs::symlink;

    let Some((guard, repo)) = init_git_repo() else {
        eprintln!("git unavailable, skipping integration test");
        return;
    };
    let repo_path = PathBuf::from(&repo);
    let container = repo_path.parent().unwrap().join(format!(
        "{}-worktrees",
        repo_path.file_name().unwrap().to_string_lossy()
    ));
    let outside = guard.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    symlink(&outside, &container).unwrap();

    let error = WorktreeService::new()
        .add_worktree(&repo, "escaped", Some("escaped"))
        .expect_err("symlink container must not redirect worktree creation");
    assert!(error.to_lowercase().contains("symlink"));
    assert!(!outside.join("escaped").exists());
}

// ---------- 真实 git 集成 ----------

/// 在临时目录初始化一个带一次提交的 git 仓库，返回 (tempdir, repo_path)。
fn init_git_repo() -> Option<(tempfile::TempDir, String)> {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    // canonicalize 解掉 Windows 8.3 短路径（CI 的 TEMP 是 RUNNER~1 形式，
    // 与 git porcelain 输出的长路径不等，is_main 判定会失败），再剥 \\?\ 前缀
    let repo = std::fs::canonicalize(&repo).unwrap();
    let repo_str = repo.to_string_lossy().to_string();
    let repo_str = repo_str
        .strip_prefix(r"\\?\")
        .unwrap_or(&repo_str)
        .to_string();
    let repo = std::path::PathBuf::from(&repo_str);

    let run = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .ok()
            .filter(|o| o.status.success())
    };

    run(&["init", "-b", "main"])?;
    std::fs::write(repo.join("a.txt"), "hello").unwrap();
    run(&["add", "."])?;
    run(&[
        "-c",
        "user.name=test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-m",
        "init",
    ])?;
    Some((dir, repo_str))
}

#[test]
fn add_list_remove_worktree_roundtrip() {
    let Some((_guard, repo)) = init_git_repo() else {
        eprintln!("git unavailable, skipping integration test");
        return;
    };
    let svc = WorktreeService::new();

    // 初始只有主 worktree
    let list = svc.list_worktrees(&repo).unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].is_main);
    assert_eq!(list[0].branch, "main");

    // 新建 worktree（-b 新分支），落在 {repo}-worktrees/{name}/
    let wt_path = svc.add_worktree(&repo, "feat1", Some("feat-1")).unwrap();
    assert!(wt_path.replace('\\', "/").contains("repo-worktrees/feat1"));
    assert!(PathBuf::from(&wt_path).exists());

    let list = svc.list_worktrees(&repo).unwrap();
    assert_eq!(list.len(), 2);
    let main_count = list.iter().filter(|w| w.is_main).count();
    assert_eq!(main_count, 1, "exactly one worktree should be main");
    let feat = list.iter().find(|w| !w.is_main).unwrap();
    assert_eq!(feat.branch, "feat-1");
    assert_eq!(feat.commit.len(), 7);

    // 删除后回到 1 个
    svc.remove_worktree(&repo, &wt_path).unwrap();
    let list = svc.list_worktrees(&repo).unwrap();
    assert_eq!(list.len(), 1);
    assert!(!PathBuf::from(&wt_path).exists());
}

#[test]
fn listing_from_linked_worktree_keeps_primary_worktree_as_main() {
    let Some((_guard, repo)) = init_git_repo() else {
        eprintln!("git unavailable, skipping integration test");
        return;
    };
    let svc = WorktreeService::new();
    let linked_path = svc
        .add_worktree(&repo, "linked", Some("linked"))
        .expect("linked worktree should be created");

    let list = svc
        .list_worktrees(&linked_path)
        .expect("listing from a linked worktree should succeed");
    let main_entries = list
        .iter()
        .filter(|worktree| worktree.is_main)
        .collect::<Vec<_>>();

    assert_eq!(main_entries.len(), 1, "exactly one worktree should be main");
    assert!(paths_equivalent(&main_entries[0].path, &repo));
    assert!(list
        .iter()
        .any(|worktree| { paths_equivalent(&worktree.path, &linked_path) && !worktree.is_main }));
}

#[test]
fn add_worktree_without_branch_uses_name_as_branch() {
    let Some((_guard, repo)) = init_git_repo() else {
        eprintln!("git unavailable, skipping integration test");
        return;
    };
    let svc = WorktreeService::new();

    // 不传 branch 时 git 会以目录名自动建分支
    let wt_path = svc.add_worktree(&repo, "auto-branch", None).unwrap();
    let list = svc.list_worktrees(&repo).unwrap();
    let wt = list.iter().find(|w| !w.is_main).unwrap();
    assert_eq!(wt.branch, "auto-branch");

    svc.remove_worktree(&repo, &wt_path).unwrap();
}

#[test]
fn add_worktree_duplicate_branch_fails() {
    let Some((_guard, repo)) = init_git_repo() else {
        eprintln!("git unavailable, skipping integration test");
        return;
    };
    let svc = WorktreeService::new();

    svc.add_worktree(&repo, "wt-a", Some("dup")).unwrap();
    let err = svc.add_worktree(&repo, "wt-b", Some("dup")).unwrap_err();
    assert!(
        err.contains("Failed to create worktree"),
        "unexpected error: {}",
        err
    );
}

#[test]
fn explicit_worktree_base_preserves_dirty_source_and_uses_selected_commit() {
    let Some((_guard, repo)) = init_git_repo() else {
        return;
    };
    let run = |args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    run(&["checkout", "-b", "active"]);
    std::fs::write(Path::new(&repo).join("a.txt"), "active committed").unwrap();
    run(&["add", "."]);
    run(&[
        "-c",
        "user.name=test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-m",
        "active",
    ]);
    std::fs::write(Path::new(&repo).join("a.txt"), "dirty active work").unwrap();
    std::fs::write(Path::new(&repo).join("untracked.txt"), "keep me").unwrap();
    let before = run(&["status", "--porcelain"]);
    let svc = WorktreeService::new();
    let target = svc
        .add_worktree_from_ref(&repo, "task", Some("cc/task"), Some("refs/heads/main"))
        .unwrap();
    assert_eq!(run(&["branch", "--show-current"]), "active");
    assert_eq!(run(&["status", "--porcelain"]), before);
    assert_eq!(
        std::fs::read_to_string(Path::new(&repo).join("a.txt")).unwrap(),
        "dirty active work"
    );
    assert_eq!(
        std::fs::read_to_string(Path::new(&target).join("a.txt")).unwrap(),
        "hello"
    );
    assert!(!Path::new(&target).join("untracked.txt").exists());
}

#[test]
fn invalid_worktree_base_creates_no_checkout_or_branch() {
    let Some((_guard, repo)) = init_git_repo() else {
        return;
    };
    let svc = WorktreeService::new();
    for reference in ["", "--help", "missing-ref", "HEAD^{tree}"] {
        assert!(svc
            .add_worktree_from_ref(&repo, "task", Some("cc/task"), Some(reference))
            .is_err());
    }
    assert_eq!(svc.list_worktrees(&repo).unwrap().len(), 1);
    assert!(!Path::new(&repo)
        .parent()
        .unwrap()
        .join("repo-worktrees")
        .exists());
    let output = Command::new("git")
        .args(["branch", "--list", "cc/task"])
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(output.stdout.is_empty());
}
