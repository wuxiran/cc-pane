use super::*;

#[test]
fn same_project_converges_on_one_wsl_key() {
    let key = wsl_compare_key(r"D:\Foo");
    assert_eq!(key, "/mnt/d/foo");
    assert_eq!(wsl_compare_key("/mnt/d/Foo"), key);
    assert_eq!(wsl_compare_key(r"\\wsl.localhost\Ubuntu\mnt\d\foo"), key);
}

#[test]
fn wsl_linux_unc_matches_rollout_cwd() {
    assert_eq!(
        wsl_compare_key(r"\\wsl.localhost\Ubuntu\home\u\x"),
        wsl_compare_key("/home/u/x")
    );
    assert_ne!(
        wsl_compare_key("/home/u/Foo"),
        wsl_compare_key("/home/u/foo")
    );
}

#[test]
fn to_windows_unc_uses_wsl_localhost() {
    assert_eq!(
        to_windows_unc("/home/u/repo", "Ubuntu"),
        r"\\wsl.localhost\Ubuntu\home\u\repo"
    );
    assert_eq!(to_windows_unc("/", "Ubuntu"), r"\\wsl.localhost\Ubuntu");
    assert_eq!(to_windows_unc("", "Debian"), r"\\wsl.localhost\Debian");
}

#[test]
fn parse_wsl_unc_localhost() {
    assert_eq!(
        parse_wsl_unc(r"\\wsl.localhost\Ubuntu\home\dev\repo"),
        Some(("Ubuntu".to_string(), "/home/dev/repo".to_string()))
    );
}

#[test]
fn parse_wsl_unc_wsl_dollar_root() {
    assert_eq!(
        parse_wsl_unc(r"\\wsl$\Debian"),
        Some(("Debian".to_string(), "/".to_string()))
    );
}

#[test]
fn drive_to_wsl_posix_only_accepts_drive_paths() {
    for (path, expected) in [
        (r"D:\Work\repo", "/mnt/d/Work/repo"),
        (
            r"\\?\D:\04_workspace_rust\cc-book",
            "/mnt/d/04_workspace_rust/cc-book",
        ),
        (r"C:\", "/mnt/c"),
        ("C:", "/mnt/c"),
        ("c:/Users/u/", "/mnt/c/Users/u"),
    ] {
        assert_eq!(
            drive_to_wsl_posix(path).as_deref(),
            Some(expected),
            "{path}"
        );
    }
    for path in [
        r"\\wsl.localhost\Ubuntu\home",
        r"\\server\share",
        "/home/u",
        "C:relative",
        "relative",
        "",
    ] {
        assert_eq!(drive_to_wsl_posix(path), None, "{path}");
    }
}

#[test]
fn to_wsl_posix_honors_custom_mount_root() {
    assert_eq!(
        to_wsl_posix(r"D:\Repo", "/win/").as_deref(),
        Some("/win/d/Repo")
    );
}

#[test]
fn unc_round_trips_through_parse() {
    let unc = to_windows_unc("/home/User/Repo", "Ubuntu-24.04");
    assert_eq!(
        parse_wsl_unc(&unc),
        Some(("Ubuntu-24.04".to_string(), "/home/User/Repo".to_string()))
    );
}

#[test]
fn mnt_drive_letter_only_matches_leading_mount() {
    assert_eq!(mnt_drive_letter("/mnt/d"), Some('d'));
    assert_eq!(mnt_drive_letter("/mnt/D/x"), Some('d'));
    assert_eq!(mnt_drive_letter("/mnt/data/x"), None);
    assert_eq!(mnt_drive_letter("/home/u/mnt/a/foo"), None);
}

#[test]
fn parse_rejects_non_wsl_hosts_and_empty_distro() {
    assert_eq!(parse_wsl_unc(r"\\server\share\x"), None);
    assert_eq!(parse_wsl_unc(r"\\wsl.localhost\"), None);
    assert_eq!(parse_wsl_unc("/home/u"), None);
}
