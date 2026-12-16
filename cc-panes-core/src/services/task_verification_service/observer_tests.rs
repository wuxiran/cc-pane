use super::*;

#[test]
fn a_nested_ignored_tree_is_classified_once_and_source_directories_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(git_command(root)
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());
    std::fs::write(root.join(".gitignore"), "target/\nsrc/generated/\n").unwrap();
    let tracked = HashSet::from([PathBuf::from("target/kept.rs")]);
    let mut cache = HashMap::new();
    let mut ignored =
        |path: &str| ignored_build_path(&root.join(path), root, &tracked, &mut cache).unwrap();
    for index in 0..50 {
        assert!(ignored(&format!("target/debug/crate-{index}/out.o")));
    }
    assert!(!ignored("target/kept.rs"));
    assert!(!ignored("src/new.rs"));
    assert!(ignored("src/generated/deep/new.rs"));
    assert_eq!(
        cache,
        HashMap::from([
            (PathBuf::from("target"), true),
            (PathBuf::from("src"), false),
            (PathBuf::from("src/generated"), true),
        ])
    );
}
