use super::*;
#[test]
fn rotation_bounds_files_and_preserves_recent_records() {
    let dir = std::env::temp_dir().join(format!(
        "cc-panes-logs-{}-{}",
        std::process::id(),
        crate::server::generate_token()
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
