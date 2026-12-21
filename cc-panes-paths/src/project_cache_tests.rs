use super::*;

#[test]
fn key_is_stable_and_has_slug_and_16_hex_hash() {
    let path = Path::new("/srv/work/My Project!");
    let key = project_cache_key(path);
    assert_eq!(key, project_cache_key(path));
    let (slug, hash) = key.rsplit_once('-').unwrap();
    assert_eq!(slug, "my-project");
    assert_eq!(hash.len(), 16);
    assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
}

#[test]
fn trailing_separators_and_backslashes_do_not_change_the_key() {
    assert_eq!(
        project_cache_key(Path::new("/srv/work/app/")),
        project_cache_key(Path::new("/srv/work/app"))
    );
    assert_eq!(
        project_cache_key(Path::new(r"D:\work\app\")),
        project_cache_key(Path::new("D:/work/app"))
    );
}

#[test]
fn drive_paths_are_case_insensitive_and_match_wsl_mounts() {
    let windows = project_cache_key(Path::new(r"D:\Work\App"));
    assert_eq!(windows, project_cache_key(Path::new(r"d:\work\app")));
    assert_eq!(windows, project_cache_key(Path::new("/mnt/d/Work/App")));
    assert_eq!(
        windows,
        project_cache_key(Path::new(r"\\wsl.localhost\Ubuntu\mnt\d\Work\App"))
    );
}

#[test]
fn different_paths_get_different_keys() {
    let a = project_cache_key(Path::new("/srv/a/app"));
    let b = project_cache_key(Path::new("/srv/b/app"));
    assert_ne!(a, b);
    assert!(a.starts_with("app-") && b.starts_with("app-"));
}

#[test]
fn unc_paths_keep_their_case() {
    assert_ne!(
        project_cache_key(Path::new(r"\\nas\Share\App")),
        project_cache_key(Path::new(r"\\nas\share\app"))
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_paths_are_case_insensitive() {
    assert_eq!(
        project_cache_key(Path::new("/Users/me/Work/App")),
        project_cache_key(Path::new("/users/me/work/app"))
    );
}

#[cfg(not(target_os = "macos"))]
#[test]
fn posix_paths_are_case_sensitive_off_macos() {
    assert_ne!(
        project_cache_key(Path::new("/home/me/App")),
        project_cache_key(Path::new("/home/me/app"))
    );
}

#[test]
fn slug_is_ascii_bounded_and_never_empty() {
    let long = format!("/x/{}", "a".repeat(80));
    let slug = project_cache_key(Path::new(&long))
        .rsplit_once('-')
        .unwrap()
        .0
        .to_string();
    assert_eq!(slug.len(), 32);

    let key = project_cache_key(Path::new("/x/项目"));
    assert!(key.starts_with("project-"), "{key}");
    assert!(key.is_ascii());
}

#[test]
fn cache_dir_lives_under_data_dir_project_cache() {
    let data = std::env::temp_dir().join("cc-panes-paths-data");
    let project = Path::new("/srv/work/app");
    let dir = project_cache_dir_in(&data, project);
    assert_eq!(
        dir,
        data.join(PROJECT_CACHE_DIR_NAME)
            .join(project_cache_key(project))
    );
    let resolver = DataDirResolver::new(None, None, Some(data.display().to_string()));
    assert_eq!(resolver.project_cache_dir(project), dir);
}

#[cfg(target_os = "macos")]
#[test]
fn known_macos_key_is_stable_across_releases() {
    // Changing the key derivation orphans every existing cache: keep this value.
    assert_eq!(
        project_cache_key(Path::new(
            "/Users/wuxiran/Library/CloudStorage/SynologyDrive-wxr/workspace/hseip-enterprise-workspace"
        )),
        "hseip-enterprise-workspace-9a3860e3d8f2a3e4"
    );
}
