use super::*;

#[test]
fn plain_paths_are_untouched() {
    // 各平台都不该改写普通路径
    assert_eq!(
        simplify_path_str("/home/user/project"),
        "/home/user/project"
    );
}

#[test]
fn option_none_passes_through() {
    assert_eq!(simplify_opt_path_str(None), None);
}

#[test]
fn idempotent() {
    let once = simplify_path_str(r"\\?\C:\Users\me\proj");
    let twice = simplify_path_str(&once);
    assert_eq!(once, twice);
}

#[test]
fn normalize_project_path_uppercases_drive_and_trims_separator() {
    assert_eq!(
        normalize_project_path(r"d:\Users\me\proj\\"),
        PathBuf::from(r"D:\Users\me\proj")
    );
    assert_eq!(
        normalize_project_path("d:/Users/me/proj/"),
        PathBuf::from("D:/Users/me/proj")
    );
}

#[test]
fn normalize_project_path_preserves_roots() {
    assert_eq!(normalize_project_path(r"c:\"), PathBuf::from(r"C:\"));
    assert_eq!(normalize_project_path("/"), PathBuf::from("/"));
    assert_eq!(
        normalize_project_path(r"\\server\share\"),
        PathBuf::from(r"\\server\share\")
    );
}

#[test]
fn normalize_project_path_is_idempotent_and_keeps_unix_case() {
    let unix = PathBuf::from("/home/User/Project");
    assert_eq!(normalize_project_path(&unix), unix);

    let once = normalize_project_path(r"d:\Users\me\proj\\");
    assert_eq!(normalize_project_path(&once), once);
}

#[test]
fn drive_paths_are_equivalent_ignoring_case_and_separator_style() {
    assert!(paths_equivalent(r"d:\Users\Me\proj\", "D:/users/me/PROJ"));
    assert!(paths_equivalent(
        r"\\?\d:\Users\Me\proj",
        "D:/users/me/PROJ/"
    ));
    assert!(!paths_equivalent(r"D:\proj", r"E:\proj"));
    assert!(!paths_equivalent("C:", "C:/"));
}

#[test]
fn ordinary_unc_paths_remain_case_sensitive() {
    assert!(paths_equivalent(
        r"\\server\share\Folder\",
        "//server/share/Folder"
    ));
    assert!(!paths_equivalent(
        r"\\server\share\Folder",
        r"\\server\share\folder"
    ));
    assert!(paths_equivalent(
        r"\\?\UNC\server\share\Folder\",
        r"\\?\UNC\server\share\Folder"
    ));
    assert!(!paths_equivalent(
        r"\\?\UNC\server\share\Folder",
        r"\\?\UNC\server\share\folder"
    ));
}

#[test]
fn wsl_linux_paths_are_case_and_distro_sensitive() {
    assert!(!paths_equivalent(
        r"\\wsl.localhost\Ubuntu\home\User\proj",
        r"\\wsl.localhost\Ubuntu\home\user\proj"
    ));
    assert!(!paths_equivalent(
        r"\\wsl.localhost\Ubuntu\home\user\proj",
        r"\\wsl.localhost\ubuntu\home\user\proj"
    ));
}

#[test]
fn wsl_mounted_drive_paths_only_fold_the_windows_portion() {
    assert!(paths_equivalent(
        r"\\wsl.localhost\Ubuntu\mnt\d\Users\Me\proj\",
        r"\\wsl.localhost\Ubuntu\mnt\D\users\me\PROJ"
    ));
    assert!(!paths_equivalent(
        r"\\wsl.localhost\Ubuntu\mnt\d\Users\Me\proj",
        r"\\wsl.localhost\ubuntu\mnt\d\Users\Me\proj"
    ));
    assert!(!paths_equivalent(
        r"\\wsl$\Ubuntu\mnt\d\Users\Me\proj",
        r"\\wsl.localhost\Ubuntu\mnt\d\Users\Me\proj"
    ));
}

#[test]
fn comparison_key_keeps_wsl_linux_case() {
    assert_eq!(
        comparison_key(r"\\wsl.localhost\Ubuntu\home\User\Repo\"),
        "//wsl.localhost/Ubuntu/home/User/Repo"
    );
    assert_eq!(comparison_key(r"D:\Repo\App"), "d:/repo/app");
    assert_eq!(
        comparison_key(r"\\wsl.localhost\Ubuntu\mnt\D\Repo"),
        "//wsl.localhost/Ubuntu/mnt/d/repo"
    );
}

#[test]
fn path_starts_with_respects_components() {
    assert!(path_starts_with(r"D:\Repo\App\src", r"d:/repo/app"));
    assert!(path_starts_with(r"D:\Repo\App", r"D:\Repo\App\"));
    assert!(!path_starts_with(r"D:\Repo\App-other", r"D:\Repo\App"));
    assert!(path_starts_with(r"C:\anything", r"C:\"));
    assert!(path_starts_with(
        r"\\wsl.localhost\Ubuntu\home\User\Repo\src",
        r"\\wsl.localhost\Ubuntu\home\User\Repo"
    ));
    assert!(!path_starts_with(
        r"\\wsl.localhost\Ubuntu\home\User\Repo\src",
        r"\\wsl.localhost\Ubuntu\home\user\Repo"
    ));
    assert!(path_starts_with("/", "/"));
    assert!(path_starts_with("/home/u", "/"));
}

#[cfg(windows)]
#[test]
fn strips_verbatim_disk_prefix() {
    assert_eq!(
        simplify_path_str(r"\\?\C:\Users\wuxiran\.cc-panes-dev\workspaces\default"),
        r"C:\Users\wuxiran\.cc-panes-dev\workspaces\default"
    );
    assert_eq!(simplify_path_str(r"C:\Users\me"), r"C:\Users\me");
}

#[cfg(windows)]
#[test]
fn keeps_unsafe_verbatim_paths_intact() {
    // `\\?\UNC\...` 不能靠裸剥前缀降级，dunce 保持原样
    let unc = r"\\?\UNC\server\share\dir";
    assert_eq!(simplify_path_str(unc), unc);
}

#[cfg(not(windows))]
#[test]
fn is_noop_on_unix() {
    // Unix 下 `\\?\` 只是普通文件名字符，绝不能被改写
    let weird = r"/tmp/\\?\C:\weird";
    assert_eq!(simplify_path_str(weird), weird);
}
