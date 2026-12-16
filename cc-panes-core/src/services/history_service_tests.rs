use super::{
    enqueue_history_batch, equivalent_path_key, DebounceBatch, HistoryEvent, HistoryService,
    DEBOUNCE_BATCH_PATH_LIMIT,
};
use notify::{event::Flag, Event, EventKind};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tempfile::tempdir;

fn file_changed(path: impl Into<PathBuf>) -> HistoryEvent {
    HistoryEvent::FileChanged {
        project_path: PathBuf::from("/project"),
        file_path: path.into(),
        branch: "main".to_string(),
    }
}

fn file_removed(path: impl Into<PathBuf>) -> HistoryEvent {
    HistoryEvent::FileRemoved {
        project_path: PathBuf::from("/project"),
        file_path: path.into(),
        branch: "main".to_string(),
    }
}

#[test]
fn bounded_event_channel_drops_overflowing_batch_and_warns_once() {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let overflow_warned = AtomicBool::new(false);

    assert!(!enqueue_history_batch(
        &tx,
        vec![file_changed("first.rs")],
        &overflow_warned,
    ));
    assert!(enqueue_history_batch(
        &tx,
        vec![file_changed("second.rs"), file_changed("third.rs")],
        &overflow_warned,
    ));
    assert!(!enqueue_history_batch(
        &tx,
        vec![file_changed("fourth.rs")],
        &overflow_warned,
    ));

    let queued = rx.try_recv().unwrap();
    assert_eq!(queued.len(), 1);
    assert!(rx.try_recv().is_err());
    assert!(overflow_warned.load(Ordering::Relaxed));
}

#[test]
fn bounded_event_channel_backpressures_instead_of_dropping_removals() {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let overflow_warned = Arc::new(AtomicBool::new(false));
    assert!(!enqueue_history_batch(
        &tx,
        vec![file_changed("queued.rs")],
        &overflow_warned,
    ));

    let warned = overflow_warned.clone();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = enqueue_history_batch(&tx, vec![file_removed("removed.rs")], &warned);
        done_tx.send(result).unwrap();
    });

    assert!(done_rx
        .recv_timeout(std::time::Duration::from_millis(50))
        .is_err());
    assert_eq!(
        rx.recv_timeout(std::time::Duration::from_secs(1))
            .unwrap()
            .len(),
        1
    );
    assert!(done_rx
        .recv_timeout(std::time::Duration::from_secs(1))
        .unwrap());
    let preserved = rx.recv_timeout(std::time::Duration::from_secs(1)).unwrap();
    assert!(matches!(
        preserved.as_slice(),
        [HistoryEvent::FileRemoved { .. }]
    ));
}

#[test]
fn debounce_batch_drops_changes_but_preserves_removals_after_path_limit() {
    let mut batch = DebounceBatch::default();
    let at_limit = (0..DEBOUNCE_BATCH_PATH_LIMIT)
        .map(|index| file_changed(format!("file-{index}.rs")))
        .collect();

    assert!(!batch.push(at_limit));
    assert!(batch.push(vec![file_changed("overflow.rs")]));
    assert!(!batch.push(vec![file_removed("removed-after-overflow.rs")]));
    let events = batch
        .into_events()
        .expect("removal events must survive overflow");
    assert!(matches!(
        events.as_slice(),
        [HistoryEvent::FileRemoved { file_path, .. }]
            if file_path == &PathBuf::from("removed-after-overflow.rs")
    ));
}

#[test]
fn deleting_two_hundred_files_produces_two_hundred_tombstones() {
    let dir = tempdir().unwrap();
    let service = HistoryService::new();
    service.init_project_history(dir.path()).unwrap();
    let repo = service.get_or_create_repo(dir.path()).unwrap();
    let mut batch = DebounceBatch::default();

    for index in 0..200 {
        let relative = format!("src/file-{index}.rs");
        repo.save_version(&relative, b"before delete", false, "main", 0)
            .unwrap();
        batch.push(vec![HistoryEvent::FileRemoved {
            project_path: dir.path().to_path_buf(),
            file_path: dir.path().join(&relative),
            branch: "main".to_string(),
        }]);
    }

    for event in batch.into_events().expect("removals must not overflow") {
        if let HistoryEvent::FileRemoved {
            project_path,
            file_path,
            branch,
        } = event
        {
            HistoryService::process_file_removed(
                &service.repos,
                &project_path,
                &file_path,
                &branch,
            )
            .unwrap();
        }
    }

    assert_eq!(service.list_deleted_files(dir.path()).unwrap().len(), 200);
}

#[test]
fn notify_rescan_and_error_events_are_warned_and_ignored() {
    let project_path = PathBuf::from("/project");
    let (tx, rx) = std::sync::mpsc::sync_channel(2);
    let branch_cache = Arc::new(Mutex::new(HashMap::new()));
    let silence_until = Arc::new(Mutex::new(HashMap::new()));
    let overflow_warned = AtomicBool::new(false);
    let rescan = Event::new(EventKind::Other).set_flag(Flag::Rescan);

    HistoryService::handle_notify_result(
        &project_path,
        Ok(rescan),
        &tx,
        &branch_cache,
        &silence_until,
        &overflow_warned,
    );
    HistoryService::handle_notify_result(
        &project_path,
        Err(notify::Error::generic("watcher overflow")),
        &tx,
        &branch_cache,
        &silence_until,
        &overflow_warned,
    );

    assert!(rx.try_recv().is_err());
}

#[test]
fn init_project_history_does_not_start_watcher() {
    let dir = tempdir().unwrap();
    let service = HistoryService::new();

    service.init_project_history(dir.path()).unwrap();

    assert_eq!(service.watcher_count(), 0);
}

#[test]
fn map_keys_use_platform_aware_path_equivalence() {
    let map = HashMap::from([(PathBuf::from(r"D:\Code\Project"), ())]);

    assert_eq!(
        equivalent_path_key(&map, std::path::Path::new("d:/code/project/")),
        Some(PathBuf::from(r"D:\Code\Project"))
    );
    assert_eq!(
        equivalent_path_key(&map, std::path::Path::new(r"D:\Code\Other")),
        None
    );
}

#[test]
fn start_watching_is_idempotent_for_normalized_path() {
    let dir = tempdir().unwrap();
    let service = HistoryService::new();
    let with_trailing_separator = format!("{}/", dir.path().display());

    service.start_watching(dir.path()).unwrap();
    service
        .start_watching(std::path::Path::new(&with_trailing_separator))
        .unwrap();

    assert_eq!(service.watcher_count(), 1);
    assert!(service.is_watching(dir.path()));
}

#[test]
fn relative_to_project_folds_drive_components_safely() {
    assert_eq!(
        HistoryService::relative_to_project(
            std::path::Path::new(r"\\?\d:\Code\Project\src\main.rs"),
            std::path::Path::new(r"D:\code\project"),
        ),
        Some(std::path::PathBuf::from("src/main.rs"))
    );
    assert_eq!(
        HistoryService::relative_to_project(
            std::path::Path::new(r"D:\code\project-copy\src\main.rs"),
            std::path::Path::new(r"D:\code\project"),
        ),
        None
    );
}

#[test]
fn relative_to_project_does_not_fold_unc_or_unix_case() {
    assert_eq!(
        HistoryService::relative_to_project(
            std::path::Path::new(r"\\server\share\Project\src\main.rs"),
            std::path::Path::new(r"\\server\share\project"),
        ),
        None
    );
    assert_eq!(
        HistoryService::relative_to_project(
            std::path::Path::new("/home/User/project/src/main.rs"),
            std::path::Path::new("/home/user/project"),
        ),
        None
    );
}

#[test]
fn ext_pattern_matches_only_extension_boundary() {
    // `*.js` 精确匹配 .js，不连带 .mjs / .cjs
    assert!(HistoryService::matches_pattern("a/foo.js", "*.js"));
    assert!(!HistoryService::matches_pattern("a/foo.mjs", "*.js"));
    assert!(!HistoryService::matches_pattern("a/foo.cjs", "*.js"));
    // `*.log` 不误伤 changelog / catalog
    assert!(HistoryService::matches_pattern("build.log", "*.log"));
    assert!(!HistoryService::matches_pattern("CHANGELOG", "*.log"));
    assert!(!HistoryService::matches_pattern("docs/catalog", "*.log"));
}

#[test]
fn dir_and_exact_patterns_still_work() {
    assert!(HistoryService::matches_pattern("target/x", "target/**"));
    assert!(HistoryService::matches_pattern(
        "crates/app/target/x",
        "target/**"
    ));
    assert!(!HistoryService::matches_pattern("target2/x", "target/**"));
    assert!(!HistoryService::matches_pattern(
        "crates/app/target2/x",
        "target/**"
    ));
    assert!(HistoryService::matches_pattern(
        "packages/app/node_modules/pkg/index.js",
        "node_modules"
    ));
    assert!(HistoryService::matches_pattern(
        "src/gen/output.rs",
        "src/gen/**"
    ));
    assert!(!HistoryService::matches_pattern(
        "nested/src/gen/output.rs",
        "src/gen/**"
    ));
    assert!(HistoryService::matches_pattern(".env", ".env"));
}

#[test]
fn builtin_patterns_extend_legacy_project_config() {
    let legacy_patterns = vec!["node_modules/**".to_string(), "target/**".to_string()];

    assert!(HistoryService::should_ignore(
        "packages/app/.next/cache/data",
        &legacy_patterns
    ));
    assert!(HistoryService::should_ignore(
        "src/__pycache__/module.pyc",
        &legacy_patterns
    ));
    assert!(!HistoryService::should_ignore(
        "src/not__pycache__/module.py",
        &legacy_patterns
    ));
}

#[test]
fn ignored_noise_skips_build_output_but_keeps_git_and_mixed_events() {
    let project = std::path::Path::new("/workspace/project");
    let paths = |items: &[&str]| -> Vec<PathBuf> { items.iter().map(PathBuf::from).collect() };

    assert!(HistoryService::event_is_ignored_noise(
        project,
        &paths(&[
            "/workspace/project/target/debug/deps/a.rlib",
            "/workspace/project/node_modules/pkg/index.js",
        ])
    ));
    // checkout 改写 HEAD：必须走分支检测。
    assert!(!HistoryService::event_is_ignored_noise(
        project,
        &paths(&["/workspace/project/.git/HEAD"])
    ));
    // 混有真实源码的事件保持原流程。
    assert!(!HistoryService::event_is_ignored_noise(
        project,
        &paths(&[
            "/workspace/project/target/x",
            "/workspace/project/src/main.rs"
        ])
    ));
    assert!(!HistoryService::event_is_ignored_noise(project, &[]));
}

#[test]
fn dispatch_prefilter_rejects_root_builtin_directory_only() {
    let project = std::path::Path::new("/workspace/project");

    assert!(HistoryService::is_builtin_ignored_event_path(
        project,
        std::path::Path::new("/workspace/project/node_modules/pkg/index.js")
    ));
    assert!(!HistoryService::is_builtin_ignored_event_path(
        project,
        std::path::Path::new("/workspace/project/src/node_modules/pkg/index.js")
    ));
    assert!(!HistoryService::is_builtin_ignored_event_path(
        project,
        std::path::Path::new("/workspace/project/node_modules-copy/index.js")
    ));
}
