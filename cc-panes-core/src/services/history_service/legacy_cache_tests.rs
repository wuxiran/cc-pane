use super::*;
use crate::repository::HistoryFileRepository;
use std::fs;
use tempfile::tempdir;

#[test]
fn cleanup_detaches_and_removes_only_the_legacy_cache() {
    let dir = tempdir().unwrap();
    let project = dir.path();
    let legacy = project_dirs::project_cache_dir(project).join("history");
    {
        let repo = HistoryFileRepository::open_at(project, legacy.clone()).unwrap();
        repo.save_version("a.txt", b"old", false, "main", 0)
            .unwrap();
    }
    let prompts = project_dirs::ensure_project_resident_subdir(project, "prompts").unwrap();
    fs::write(prompts.join("p.md"), "in use").unwrap();
    fs::write(project.join(".ccpanes").join("config.toml"), "").unwrap();

    let service = HistoryService::new();
    service.init_project_history(project).unwrap();
    let repo = service.get_or_create_repo(project).unwrap();
    repo.save_version("a.txt", b"new", false, "main", 0)
        .unwrap();
    assert_eq!(service.list_versions(project, "a.txt").unwrap().len(), 2);

    let report = service.cleanup_legacy_project_cache(project).unwrap();
    // history.db + one blob.
    assert_eq!(report.removed_files, 2, "{report:?}");
    assert!(report.freed_bytes > 0);
    assert_eq!(report.failed_files, 0);
    assert!(!legacy.exists());
    assert!(prompts.join("p.md").is_file());
    assert!(project.join(".ccpanes").join("config.toml").is_file());

    // History keeps working on the machine-local database alone.
    assert_eq!(service.list_versions(project, "a.txt").unwrap().len(), 1);
    repo.save_version("a.txt", b"newer", false, "main", 0)
        .unwrap();
    assert_eq!(service.list_versions(project, "a.txt").unwrap().len(), 2);
}

#[test]
fn cleanup_rejects_non_local_paths() {
    let service = HistoryService::new();
    assert!(service
        .cleanup_legacy_project_cache(Path::new("ssh://host/srv/app"))
        .is_err());
}
