use super::*;

#[test]
fn the_same_remote_directory_always_maps_to_one_local_directory() {
    let data = tempfile::tempdir().unwrap();
    let dir = |id: &str, name: &str, path: &str| {
        local_dir(data.path(), id, name, &RemoteRoot::new(path).unwrap())
    };
    let first = dir("m", "RTX 5090 (A/B)", r"D:\Work\App");
    assert_eq!(first.file_name().unwrap(), "App@RTX-5090--A-B");
    assert_eq!(first.parent(), dir("m", "x", "d:/work/App/").parent());
    assert_ne!(dir("m", "x", "/srv/app"), dir("m", "x", "/srv/App"));
    assert_ne!(dir("m", "x", "/srv/app"), dir("n", "x", "/srv/app"));
    // 机器改名后仍用原来的目录
    std::fs::create_dir_all(&first).unwrap();
    std::fs::write(first.join(MARKER_FILE), "{}").unwrap();
    assert_eq!(dir("m", "renamed", r"D:\Work\App"), first);
}

#[test]
fn instructions_include_the_remote_project_rules() {
    let root = RemoteRoot::new(r"D:\work").unwrap();
    let text = instructions_text("5090", &root, Some("Use tabs."));
    assert!(text.contains("PowerShell") && text.contains(r"D:\work") && text.contains("Use tabs."));
    assert!(!instructions_text("5090", &root, None).contains("Project instructions"));
}
