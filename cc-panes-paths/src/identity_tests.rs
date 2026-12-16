use super::*;

#[test]
fn canonicalizes_windows_drive_variants() {
    assert_eq!(canonical_project_path(r"d:\Repo\App\\"), r"D:\Repo\App");
    assert_eq!(canonical_project_path("d:/Repo/App/"), r"D:\Repo\App");
    assert_eq!(canonical_project_path(r"\\?\d:\Repo\App"), r"D:\Repo\App");
    assert_eq!(canonical_project_path(r"d:\"), r"D:\");
}

#[test]
fn canonicalizes_mnt_and_wsl_unc_drive_paths() {
    let expected = r"D:\Repos\App";
    assert_eq!(canonical_project_path("/mnt/d/Repos/App/"), expected);
    assert_eq!(
        canonical_project_path(r"\\wsl.localhost\Ubuntu\mnt\d\Repos\App"),
        expected
    );
    assert_eq!(
        canonical_project_path(r"\\wsl$\Ubuntu-24.04\mnt\D\Repos\App\\"),
        expected
    );
    assert_eq!(canonical_project_path("/mnt/d"), r"D:\");
}

#[test]
fn drive_identity_is_case_insensitive_across_all_forms() {
    let windows = r"D:\Repos\App";
    assert!(project_paths_equivalent(windows, "/mnt/d/repos/app/"));
    assert!(project_paths_equivalent(
        windows,
        r"\\wsl.localhost\Ubuntu\mnt\d\REPOS\APP"
    ));
    assert!(project_paths_equivalent(
        r"\\wsl$\Ubuntu\mnt\d\Repos\App",
        r"d:\repos\app"
    ));
}

#[test]
fn canonicalizes_wsl_linux_unc_without_case_folding() {
    assert_eq!(
        canonical_project_path(r"\\wsl$\Ubuntu\home\User\Repo\\"),
        r"\\wsl.localhost\Ubuntu\home\User\Repo"
    );
    assert!(project_paths_equivalent(
        r"\\wsl$\Ubuntu\home\User\Repo",
        r"\\wsl.localhost\Ubuntu\home\User\Repo"
    ));
    assert!(!project_paths_equivalent(
        r"\\wsl.localhost\Ubuntu\home\User\Repo",
        r"\\wsl.localhost\Ubuntu\home\user\Repo"
    ));
    assert!(!project_paths_equivalent(
        r"\\wsl.localhost\Ubuntu\home\User\Repo",
        r"\\wsl.localhost\ubuntu\home\User\Repo"
    ));
}

#[test]
fn keeps_unknown_unc_posix_and_ssh_case_sensitive() {
    assert!(project_paths_equivalent(
        r"\\server\share\Folder\\",
        "//server/share/Folder/"
    ));
    assert!(!project_paths_equivalent(
        r"\\server\share\Folder",
        r"\\server\share\folder"
    ));
    assert!(!project_paths_equivalent(
        "/home/User/Repo",
        "/home/user/Repo"
    ));

    let ssh = "ssh://dev@example.com/home/Repo/";
    assert_eq!(canonical_project_path(ssh), ssh);
    assert!(!project_paths_equivalent(
        ssh,
        "ssh://dev@example.com/home/repo/"
    ));
}

#[test]
fn canonicalization_is_idempotent() {
    for path in [
        r"d:\Repos\App\\",
        "/mnt/d/Repos/App/",
        r"\\wsl$\Ubuntu\mnt\d\Repos\App",
        r"\\wsl$\Ubuntu\home\User\Repo\\",
        r"\\server\share\Folder\\",
        "ssh://dev@example.com/home/Repo/",
    ] {
        let once = canonical_project_path(path);
        assert_eq!(canonical_project_path(&once), once, "path: {path}");
    }
}
