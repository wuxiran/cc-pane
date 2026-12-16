use super::*;

#[test]
fn only_existing_absolute_dirs_are_remembered() {
    assert!(!remember_process_resource_dir(Path::new("relative/dir")));
    assert!(!remember_process_resource_dir(Path::new(
        "/definitely/not/here/ccpanes"
    )));
    let temp = tempfile::tempdir().unwrap();
    assert!(remember_process_resource_dir(temp.path()));
    assert_eq!(process_resource_dir().as_deref(), Some(temp.path()));
    *PROCESS_RESOURCE_DIR.write() = None;
}
