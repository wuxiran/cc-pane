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

/// macOS reports lost events as a rescan of the watched root.
#[cfg(unix)]
#[test]
fn lost_events_fall_back_to_comparing_source_files() {
    let outcome = |edit: bool| {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let git = |args: &[&str]| {
            assert!(git_command(&root).args(args).status().unwrap().success());
        };
        git(&["init", "-q"]);
        std::fs::write(root.join("code.rs"), "original").unwrap();
        git(&["add", "."]);
        let observer = CodeObserver::start(&root).unwrap();
        // Replace the live event source, so only the reported loss is left.
        let (sink, events) = mpsc::channel();
        let rescan = Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
        sink.send(Ok(rescan.add_path(root.clone()))).unwrap();
        drop(sink);
        let observed_root = root.clone();
        let classifier = std::thread::spawn(move || {
            let mut changes = Changes::default();
            for event in events {
                record_event(
                    &mut changes,
                    event,
                    &observed_root,
                    &HashSet::new(),
                    &mut HashMap::new(),
                );
            }
            changes
        });
        if edit {
            std::fs::write(root.join("code.rs"), "temporary").unwrap();
            std::fs::write(root.join("code.rs"), "original").unwrap();
        }
        CodeObserver {
            classifier,
            ..observer
        }
        .finish()
        .unwrap()
    };
    assert!(!outcome(false));
    assert!(outcome(true));
}
