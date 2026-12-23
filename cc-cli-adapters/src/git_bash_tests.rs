use super::*;
use std::fs;

fn touch(path: PathBuf) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "").unwrap();
    path
}

#[test]
fn finds_bash_next_to_the_git_on_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Git");
    let bash = touch(root.join("bin/bash.exe"));
    for location in ["cmd", "bin", "mingw64/bin"] {
        touch(root.join(location).join("git.exe"));
        let dirs = [root.join(location)].into_iter();
        assert_eq!(find_in(None, dirs, std::iter::empty()), Some(bash.clone()));
    }
}

#[test]
fn ignores_the_wsl_bash_on_path_and_falls_back_to_install_folders() {
    let dir = tempfile::tempdir().unwrap();
    let system32 = dir.path().join("System32");
    touch(system32.join("bash.exe"));
    let installed = touch(dir.path().join("Git/bin/bash.exe"));
    let search =
        |roots: Vec<PathBuf>| find_in(None, [system32.clone()].into_iter(), roots.into_iter());
    assert_eq!(search(vec![]), None);
    assert_eq!(search(vec![dir.path().join("Git")]), Some(installed));
}

#[test]
fn a_configured_path_wins_when_it_exists() {
    let dir = tempfile::tempdir().unwrap();
    let configured = touch(dir.path().join("custom/bash.exe"));
    touch(dir.path().join("Git/bin/bash.exe"));
    let roots = || [dir.path().join("Git")].into_iter();
    let search = |path: PathBuf| find_in(Some(path), std::iter::empty(), roots());
    assert_eq!(search(configured.clone()), Some(configured));
    assert_eq!(
        search(dir.path().join("missing.exe")),
        Some(dir.path().join("Git/bin/bash.exe"))
    );
}
