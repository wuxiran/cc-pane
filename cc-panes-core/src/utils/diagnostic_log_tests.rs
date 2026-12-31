use super::*;
#[test]
fn rotation_bounds_files_and_preserves_recent_records() {
    let dir = std::env::temp_dir().join(format!(
        "cc-panes-logs-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mut log = RollingLog::open(dir.join("daemon.log"), 20).unwrap();
    for i in 0..25 {
        log.write(format!("event-{i:02}\n").as_bytes()).unwrap();
    }
    drop(log);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), RETAINED_FILES);
    assert!(std::fs::read_to_string(dir.join("daemon.log"))
        .unwrap()
        .contains("event-24"));
    for entry in std::fs::read_dir(&dir).unwrap() {
        assert!(entry.unwrap().metadata().unwrap().len() <= 20);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn events_reach_the_file_once_it_is_attached() {
    let dir = std::env::temp_dir().join(format!("cc-panes-log-attach-{}", uuid::Uuid::new_v4()));
    let (tx, rx) = mpsc::sync_channel(8);
    let worker = std::thread::spawn(move || run_writer(rx, &AtomicU64::new(0), Console::Stderr));
    let guard = LogGuard(LogWriter {
        tx,
        dropped: Arc::new(AtomicU64::new(0)),
    });
    guard
        .0
        .tx
        .send(Message::Event(b"before\n".to_vec()))
        .unwrap();
    guard.log_to(&dir, "web.log");
    guard
        .0
        .tx
        .send(Message::Event(b"after\n".to_vec()))
        .unwrap();
    drop(guard);
    worker.join().unwrap();
    let text = std::fs::read_to_string(dir.join("logs/web.log")).unwrap();
    assert_eq!(text, "after\n");
    std::fs::remove_dir_all(dir).unwrap();
}
