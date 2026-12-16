use super::*;

#[test]
fn shared_frontend_backend_identity_contract() {
    #[derive(serde::Deserialize)]
    struct Case {
        input: String,
        key: String,
    }
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("../../tests/fixtures/project_identity.json")).unwrap();
    for case in cases {
        assert_eq!(
            project_identity_key(&case.input),
            case.key,
            "{}",
            case.input
        );
    }
}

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
fn persisted_path_repair_preserves_usable_unix_mnt_form() {
    let repaired = repair_project_path_for_host_with(
        "/mnt/d/Repos/App",
        super::super::HostPlatform::Unix,
        |path| path == "/mnt/d/Repos/App",
    );

    assert_eq!(repaired, "/mnt/d/Repos/App");
}

#[test]
fn persisted_path_repair_recovers_unusable_cross_host_forms() {
    let unix = repair_project_path_for_host_with(
        r"D:\Repos\App",
        super::super::HostPlatform::Unix,
        |path| path == "/mnt/d/Repos/App",
    );
    let windows = repair_project_path_for_host_with(
        "/mnt/d/Repos/App",
        super::super::HostPlatform::Windows,
        |path| path == r"D:\Repos\App",
    );

    assert_eq!(unix, "/mnt/d/Repos/App");
    assert_eq!(windows, r"D:\Repos\App");
}

#[test]
fn reexported_identity_key_keeps_historical_name() {
    assert_eq!(project_identity_key("/mnt/d/Repos/App"), r"d:\repos\app");
}
