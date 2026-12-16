use super::*;

#[test]
fn stash_moves_into_timestamp_dir_and_avoids_collisions() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("backups");
    let mut session = BackupSession::new(&root);
    assert!(session.dir().is_none());

    for _ in 0..2 {
        let source = tmp.path().join("skill");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("SKILL.md"), "x").unwrap();
        session.stash("pdf", &source).unwrap();
        assert!(!source.exists());
    }
    let dir = session.dir().unwrap().to_path_buf();
    assert!(is_backup_dir_name(
        &dir.file_name().unwrap().to_string_lossy()
    ));
    assert!(dir.join("pdf/SKILL.md").is_file());
    assert!(dir.join("pdf-1/SKILL.md").is_file());
    assert_eq!(session.finish(), Some(dir.to_string_lossy().to_string()));
}

#[test]
fn prune_keeps_the_newest_thirty_and_ignores_foreign_dirs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for day in 1..=35 {
        std::fs::create_dir_all(root.join(format!("202611{:02}-120000", day % 31 + 1))).unwrap();
        std::fs::create_dir_all(root.join(format!("202612{:02}-120000", day))).unwrap();
    }
    std::fs::create_dir_all(root.join("keep-me")).unwrap();
    prune_backups(root, BACKUP_RETENTION);
    let mut left: Vec<String> = std::fs::read_dir(root)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    left.sort();
    assert_eq!(left.len(), BACKUP_RETENTION + 1);
    assert!(left.contains(&"keep-me".to_string()));
    assert!(left.contains(&"20261235-120000".to_string()));
    assert!(!left.iter().any(|name| name.starts_with("202611")));
}

#[test]
fn finish_without_stash_creates_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("backups");
    assert_eq!(BackupSession::new(&root).finish(), None);
    assert!(!root.exists());
}
