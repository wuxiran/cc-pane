use super::super::HistoryFileRepository;
use super::*;
use crate::models::{HistoryConfig, HistoryLabel, LabelFileSnapshot};
use rusqlite::params;
use tempfile::TempDir;

fn legacy_cache_history(project: &Path) -> PathBuf {
    project_dirs::legacy_entries(project, HISTORY_DIR)[0].clone()
}

/// A legacy history written by an older build: `<project>/.ccpanes/.cache/history`.
fn seed_legacy(project: &Path, file: &str, contents: &[&str]) -> Vec<String> {
    let repo = HistoryFileRepository::open_at(project, legacy_cache_history(project)).unwrap();
    let ids = contents
        .iter()
        .map(|content| {
            repo.save_version(file, content.as_bytes(), false, "main", 0)
                .unwrap()
                .unwrap()
                .id
        })
        .collect();
    drop(repo);
    ids
}

fn snapshot_dir(dir: &Path) -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = walk(dir)
        .into_iter()
        .map(|path| {
            let len = fs::metadata(&path).unwrap().len();
            (path.strip_prefix(dir).unwrap().display().to_string(), len)
        })
        .collect();
    out.sort();
    out
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

#[test]
fn new_writes_land_in_the_machine_cache_not_the_project() {
    let project = TempDir::new().unwrap();
    let repo = HistoryFileRepository::open(project.path()).unwrap();
    repo.save_version("a.txt", b"one", false, "main", 0)
        .unwrap();

    let machine = project_dirs::machine_cache_entry(project.path(), HISTORY_DIR);
    assert!(machine.join(DB_FILE).is_file());
    let hash = HistoryFileRepository::calculate_hash(b"one");
    assert!(machine.join(CONTENT_DIR).join(hash).is_file());
    assert!(!project.path().join(".ccpanes").exists());
    assert!(repo.legacy_history_path().is_none());
}

#[test]
fn listing_merges_legacy_and_new_versions_without_duplicates() {
    let project = TempDir::new().unwrap();
    let legacy_ids = seed_legacy(project.path(), "a.txt", &["v1", "v2"]);
    let legacy_dir = legacy_cache_history(project.path());
    let before = snapshot_dir(&legacy_dir);

    let repo = HistoryFileRepository::open(project.path()).unwrap();
    assert_eq!(repo.legacy_history_path(), Some(legacy_dir.clone()));
    let new = repo
        .save_version("a.txt", b"v3", false, "main", 0)
        .unwrap()
        .unwrap();
    // A row present in both databases is listed once.
    {
        let db = repo.db.lock().unwrap();
        db.execute(
            "INSERT INTO file_versions (id, file_path, hash, size, created_at, is_deleted, branch)
             SELECT id, file_path, hash, size, created_at, is_deleted, branch
             FROM legacy.file_versions WHERE id = ?1",
            params![legacy_ids[0]],
        )
        .unwrap();
    }

    let versions = repo.list_versions("a.txt").unwrap();
    let ids: Vec<_> = versions.iter().map(|v| v.id.clone()).collect();
    assert_eq!(
        ids,
        vec![legacy_ids[0].clone(), legacy_ids[1].clone(), new.id.clone()]
    );
    // Legacy content is read from the legacy blob folder.
    assert_eq!(
        repo.get_version_content("a.txt", &legacy_ids[1]).unwrap(),
        b"v2"
    );
    assert_eq!(repo.get_version_content("a.txt", &new.id).unwrap(), b"v3");

    let recent: Vec<_> = repo
        .get_recent_changes(10)
        .unwrap()
        .into_iter()
        .map(|c| c.version_id)
        .collect();
    assert_eq!(recent.first(), Some(&new.id));
    assert_eq!(recent.len(), 3);
    drop(repo);

    // The legacy folder was only read.
    assert_eq!(snapshot_dir(&legacy_dir), before);
}

#[test]
fn dedupe_considers_the_latest_legacy_version() {
    let project = TempDir::new().unwrap();
    seed_legacy(project.path(), "a.txt", &["same"]);
    let repo = HistoryFileRepository::open(project.path()).unwrap();
    assert!(repo
        .save_version("a.txt", b"same", false, "main", 0)
        .unwrap()
        .is_none());
}

#[test]
fn retention_never_touches_the_legacy_history() {
    let project = TempDir::new().unwrap();
    let legacy_ids = seed_legacy(project.path(), "a.txt", &["old1", "old2"]);
    let legacy_dir = legacy_cache_history(project.path());
    {
        let conn = Connection::open(legacy_dir.join(DB_FILE)).unwrap();
        conn.execute(
            "UPDATE file_versions SET created_at = '2000-01-01T00:00:00+00:00'",
            [],
        )
        .unwrap();
    }
    let before = snapshot_dir(&legacy_dir);

    let repo = HistoryFileRepository::open(project.path()).unwrap();
    repo.save_version("a.txt", b"new", false, "main", 0)
        .unwrap()
        .unwrap();
    let config = HistoryConfig {
        max_age_days: 1,
        max_versions_per_file: 1,
        ..HistoryConfig::default()
    };
    repo.cleanup_old_versions(&config).unwrap();
    repo.cleanup_by_total_size(0).unwrap();

    let ids: Vec<_> = repo
        .list_versions("a.txt")
        .unwrap()
        .into_iter()
        .map(|v| v.id)
        .collect();
    assert_eq!(ids, legacy_ids);
    assert_eq!(
        repo.get_version_content("a.txt", &legacy_ids[0]).unwrap(),
        b"old1"
    );
    drop(repo);
    assert_eq!(snapshot_dir(&legacy_dir), before);
}

#[test]
fn legacy_labels_are_listed_hidden_on_delete_and_survive_retention() {
    let project = TempDir::new().unwrap();
    let legacy_ids = seed_legacy(project.path(), "a.txt", &["v1"]);
    {
        let repo =
            HistoryFileRepository::open_at(project.path(), legacy_cache_history(project.path()))
                .unwrap();
        repo.put_label(&label("old", &legacy_ids[0])).unwrap();
    }
    let repo = HistoryFileRepository::open(project.path()).unwrap();
    // A new label pointing at a legacy version.
    repo.put_label(&label("new", &legacy_ids[0])).unwrap();
    let names: Vec<_> = repo
        .list_labels()
        .unwrap()
        .into_iter()
        .map(|l| l.id)
        .collect();
    assert_eq!(names.len(), 2);

    repo.cleanup_old_versions(&HistoryConfig::default())
        .unwrap();
    assert_eq!(repo.list_labels().unwrap().len(), 2);

    repo.delete_label("old").unwrap();
    let names: Vec<_> = repo
        .list_labels()
        .unwrap()
        .into_iter()
        .map(|l| l.id)
        .collect();
    assert_eq!(names, vec!["new".to_string()]);
}

fn label(id: &str, version_id: &str) -> HistoryLabel {
    HistoryLabel {
        id: id.to_string(),
        name: id.to_string(),
        label_type: "manual".to_string(),
        source: "user".to_string(),
        timestamp: chrono::Utc::now().to_rfc3339(),
        file_snapshots: vec![LabelFileSnapshot {
            file_path: "a.txt".to_string(),
            version_id: version_id.to_string(),
        }],
        branch: "main".to_string(),
    }
}

#[test]
fn detach_legacy_shows_only_the_new_history() {
    let project = TempDir::new().unwrap();
    seed_legacy(project.path(), "a.txt", &["v1"]);
    let repo = HistoryFileRepository::open(project.path()).unwrap();
    repo.save_version("a.txt", b"v2", false, "main", 0)
        .unwrap()
        .unwrap();
    assert_eq!(repo.list_versions("a.txt").unwrap().len(), 2);
    repo.detach_legacy().unwrap();
    assert!(repo.legacy_history_path().is_none());
    assert_eq!(repo.list_versions("a.txt").unwrap().len(), 1);
    repo.detach_legacy().unwrap();
}

#[test]
fn open_readonly_reads_legacy_only_and_merged_histories() {
    let project = TempDir::new().unwrap();
    seed_legacy(project.path(), "a.txt", &["v1"]);
    let readonly = HistoryFileRepository::open_readonly(project.path()).unwrap();
    assert_eq!(readonly.list_versions("a.txt").unwrap().len(), 1);
    drop(readonly);
    assert!(!project_dirs::machine_cache_entry(project.path(), HISTORY_DIR).exists());

    let repo = HistoryFileRepository::open(project.path()).unwrap();
    repo.save_version("a.txt", b"v2", false, "main", 0)
        .unwrap()
        .unwrap();
    drop(repo);
    let readonly = HistoryFileRepository::open_readonly(project.path()).unwrap();
    assert_eq!(readonly.list_versions("a.txt").unwrap().len(), 2);
    assert_eq!(readonly.get_recent_changes(5).unwrap().len(), 2);
}

#[test]
fn pre_0_12_10_top_level_history_is_also_read() {
    let project = TempDir::new().unwrap();
    let top = project_dirs::legacy_entries(project.path(), HISTORY_DIR)[1].clone();
    {
        let repo = HistoryFileRepository::open_at(project.path(), top.clone()).unwrap();
        repo.save_version("b.txt", b"x", false, "main", 0).unwrap();
    }
    let repo = HistoryFileRepository::open(project.path()).unwrap();
    assert_eq!(repo.legacy_history_path(), Some(top));
    assert_eq!(repo.list_versions("b.txt").unwrap().len(), 1);
}

#[test]
fn unreadable_legacy_database_is_ignored() {
    let project = TempDir::new().unwrap();
    let legacy_dir = legacy_cache_history(project.path());
    fs::create_dir_all(&legacy_dir).unwrap();
    fs::write(legacy_dir.join(DB_FILE), b"not a database").unwrap();
    let repo = HistoryFileRepository::open(project.path()).unwrap();
    assert!(repo.legacy_history_path().is_none());
    repo.save_version("a.txt", b"v", false, "main", 0)
        .unwrap()
        .unwrap();
    assert_eq!(repo.list_versions("a.txt").unwrap().len(), 1);
}

#[test]
fn sqlite_uri_escapes_and_handles_windows_forms() {
    assert_eq!(
        sqlite_uri(Path::new("/a b/x?#%.db"), "mode=ro"),
        "file:/a b/x%3f%23%25.db?mode=ro"
    );
    assert_eq!(
        sqlite_uri(Path::new(r"C:\p\h.db"), "mode=ro"),
        "file:/C:/p/h.db?mode=ro"
    );
    assert_eq!(
        sqlite_uri(Path::new(r"\\nas\share\h.db"), "mode=ro"),
        "file:////nas/share/h.db?mode=ro"
    );
}
