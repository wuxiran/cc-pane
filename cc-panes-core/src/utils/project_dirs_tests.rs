use super::*;
use tempfile::TempDir;

#[test]
fn ensure_ccpanes_dir_writes_gitignore_once_and_keeps_user_edits() {
    let tmp = TempDir::new().unwrap();
    ensure_ccpanes_dir(tmp.path()).unwrap();
    let gitignore = ccpanes_dir(tmp.path()).join(".gitignore");
    assert!(fs::read_to_string(&gitignore).unwrap().contains(".cache/"));

    fs::write(&gitignore, "custom\n").unwrap();
    ensure_ccpanes_dir(tmp.path()).unwrap();
    assert_eq!(fs::read_to_string(&gitignore).unwrap(), "custom\n");
}

#[test]
fn machine_cache_lives_outside_the_project_and_records_its_path() {
    let tmp = TempDir::new().unwrap();
    let dir = ensure_machine_cache_subdir(tmp.path(), "history").unwrap();
    assert!(dir.is_dir());
    assert!(!dir.starts_with(tmp.path()));
    assert_eq!(dir, machine_cache_entry(tmp.path(), "history"));
    let parent = dir.parent().unwrap();
    assert_eq!(
        parent.file_name().unwrap().to_string_lossy(),
        cc_panes_paths::project_cache_key(tmp.path())
    );
    assert_eq!(
        parent.parent().unwrap().file_name().unwrap(),
        cc_panes_paths::PROJECT_CACHE_DIR_NAME
    );
    let marker = fs::read_to_string(parent.join(cc_panes_paths::PROJECT_PATH_MARKER_FILE)).unwrap();
    assert_eq!(marker.trim(), tmp.path().display().to_string());
    // Nothing is created inside the project.
    assert!(!ccpanes_dir(tmp.path()).exists());
}

#[test]
fn resolve_prefers_machine_then_legacy_cache_then_top_level() {
    let tmp = TempDir::new().unwrap();
    let project = tmp.path();
    let machine = machine_cache_entry(project, "journal");
    assert_eq!(resolve_cache_entry(project, "journal"), machine);

    let [legacy_cache, legacy_top] = legacy_entries(project, "journal");
    fs::create_dir_all(&legacy_top).unwrap();
    assert_eq!(resolve_cache_entry(project, "journal"), legacy_top);
    fs::create_dir_all(&legacy_cache).unwrap();
    assert_eq!(resolve_cache_entry(project, "journal"), legacy_cache);

    fs::create_dir_all(&machine).unwrap();
    assert_eq!(resolve_cache_entry(project, "journal"), machine);
}

#[test]
fn small_legacy_file_is_migrated_by_copy_then_delete() {
    let tmp = TempDir::new().unwrap();
    let project = tmp.path();
    let [legacy, _] = legacy_entries(project, "cli-hooks.json");
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, b"{\"tools\":{}}").unwrap();

    let target = prepare_cache_entry_for_write(project, "cli-hooks.json").unwrap();
    assert_eq!(target, machine_cache_entry(project, "cli-hooks.json"));
    assert_eq!(fs::read(&target).unwrap(), b"{\"tools\":{}}");
    assert!(!legacy.exists());
}

#[test]
fn small_legacy_folder_is_migrated_but_large_one_stays() {
    let tmp = TempDir::new().unwrap();
    let project = tmp.path();
    let [_, legacy_top] = legacy_entries(project, "journal");
    fs::create_dir_all(&legacy_top).unwrap();
    fs::write(legacy_top.join("index.md"), "idx").unwrap();
    fs::write(legacy_top.join("journal-0.md"), "j0").unwrap();
    let dir = prepare_cache_subdir_for_write(project, "journal").unwrap();
    assert_eq!(fs::read_to_string(dir.join("index.md")).unwrap(), "idx");
    assert_eq!(fs::read_to_string(dir.join("journal-0.md")).unwrap(), "j0");
    assert!(!legacy_top.exists());

    let big = TempDir::new().unwrap();
    let [legacy_cache, _] = legacy_entries(big.path(), "journal");
    fs::create_dir_all(&legacy_cache).unwrap();
    for i in 0..=SMALL_DIR_MAX_FILES {
        fs::write(legacy_cache.join(format!("f{i}")), "x").unwrap();
    }
    let dir = prepare_cache_subdir_for_write(big.path(), "journal").unwrap();
    assert!(dir.is_dir());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    assert_eq!(
        fs::read_dir(&legacy_cache).unwrap().count(),
        SMALL_DIR_MAX_FILES + 1
    );
}

#[test]
fn large_legacy_file_is_not_migrated() {
    let tmp = TempDir::new().unwrap();
    let legacy = tmp.path().join("big.json");
    fs::write(&legacy, vec![b'x'; SMALL_ENTRY_MAX_BYTES as usize]).unwrap();
    let target = tmp.path().join("out").join("big.json");
    assert!(!migrate_small_entry(&legacy, &target).unwrap());
    assert!(legacy.is_file());
    assert!(!target.exists());
}

#[test]
fn migration_io_error_keeps_legacy_and_reads_fall_back() {
    let tmp = TempDir::new().unwrap();
    let project = tmp.path().join("project");
    let [legacy, _] = legacy_entries(&project, "cli-hooks.json");
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, b"state").unwrap();

    // Target parent is a file: the copy must fail.
    let blocker = tmp.path().join("blocker");
    fs::write(&blocker, b"").unwrap();
    let target = blocker.join("cli-hooks.json");
    assert!(migrate_small_entry(&legacy, &target).is_err());
    assert!(legacy.is_file());
    assert!(!target.exists());
    assert_eq!(resolve_entry_at(target, &project, "cli-hooks.json"), legacy);
}

#[test]
fn project_resident_entries_are_recognised() {
    for name in [
        "prompts",
        "handoff-latest.md",
        "antigravity-hooks.json",
        "mcp-injected-omp.json",
        "skills-linked-codex.json",
    ] {
        assert!(is_project_resident_entry(name), "{name}");
    }
    for name in ["history", "journal", "cli-hooks.json", "plans", "models"] {
        assert!(!is_project_resident_entry(name), "{name}");
    }
}

#[test]
fn resident_prompts_dir_is_in_the_project_and_prunes_stale_files() {
    let tmp = TempDir::new().unwrap();
    let dir = ensure_project_resident_subdir(tmp.path(), "prompts").unwrap();
    assert_eq!(dir, project_cache_dir(tmp.path()).join("prompts"));
    assert!(ccpanes_dir(tmp.path()).join(".gitignore").is_file());

    let fresh = dir.join("fresh.md");
    fs::write(&fresh, "x").unwrap();
    assert_eq!(prune_stale_files(&dir, Duration::from_secs(3600)), 0);
    assert_eq!(prune_stale_files(&dir, Duration::ZERO), 1);
    assert!(!fresh.exists());
}

#[test]
fn cleanup_removes_only_legacy_entries_of_the_project_cache() {
    let tmp = TempDir::new().unwrap();
    let project = tmp.path();
    let cache = project_cache_dir(project);
    fs::create_dir_all(cache.join("history/blobs")).unwrap();
    fs::write(cache.join("history/history.db"), vec![0u8; 10]).unwrap();
    fs::write(cache.join("history/blobs/abc"), vec![0u8; 5]).unwrap();
    fs::write(cache.join("cli-hooks.json"), vec![0u8; 3]).unwrap();
    fs::create_dir_all(cache.join("prompts")).unwrap();
    fs::write(cache.join("prompts/p.md"), "keep").unwrap();
    fs::write(cache.join("mcp-injected-omp.json"), "keep").unwrap();
    // Siblings of .cache are never touched.
    fs::write(ccpanes_dir(project).join("config.toml"), "keep").unwrap();
    fs::create_dir_all(ccpanes_dir(project).join("journal")).unwrap();

    let report = cleanup_legacy_project_cache(project).unwrap();
    assert_eq!(report.removed_files, 3);
    assert_eq!(report.freed_bytes, 18);
    assert_eq!(report.failed_files, 0);
    assert!(!cache.join("history").exists());
    assert!(!cache.join("cli-hooks.json").exists());
    assert!(cache.join("prompts/p.md").is_file());
    assert!(cache.join("mcp-injected-omp.json").is_file());
    assert!(ccpanes_dir(project).join("config.toml").is_file());
    assert!(ccpanes_dir(project).join("journal").is_dir());

    // Without resident entries the folder itself goes away; a second run is a no-op.
    fs::remove_dir_all(cache.join("prompts")).unwrap();
    fs::remove_file(cache.join("mcp-injected-omp.json")).unwrap();
    assert_eq!(
        cleanup_legacy_project_cache(project).unwrap(),
        LegacyCacheCleanup::default()
    );
    assert!(!cache.exists());
    assert_eq!(
        cleanup_legacy_project_cache(project).unwrap(),
        LegacyCacheCleanup::default()
    );
}

#[cfg(unix)]
#[test]
fn cleanup_removes_symlinks_without_following_them() {
    let tmp = TempDir::new().unwrap();
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("precious"), "keep").unwrap();
    let project = tmp.path().join("project");
    let cache = project_cache_dir(&project);
    fs::create_dir_all(&cache).unwrap();
    std::os::unix::fs::symlink(&outside, cache.join("history")).unwrap();

    let report = cleanup_legacy_project_cache(&project).unwrap();
    assert_eq!(report.removed_files, 1);
    assert!(outside.join("precious").is_file());
    assert!(!cache.join("history").exists());
}

#[cfg(unix)]
#[test]
fn linked_prompt_directory_is_never_pruned() {
    let project = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let cache = project_cache_dir(project.path());
    fs::create_dir_all(&cache).unwrap();
    let prompts = cache.join("prompts");
    std::os::unix::fs::symlink(outside.path(), &prompts).unwrap();
    fs::write(outside.path().join("keep"), "data").unwrap();
    assert!(ensure_project_resident_subdir(project.path(), "prompts").is_err());
    assert_eq!(prune_stale_files(&prompts, Duration::ZERO), 0);
    assert!(outside.path().join("keep").exists());
}

#[cfg(unix)]
#[test]
fn cleanup_rejects_linked_cache_ancestors() {
    let project = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let cache = outside.path().join(CACHE_DIR);
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("keep"), "data").unwrap();
    std::os::unix::fs::symlink(outside.path(), ccpanes_dir(project.path())).unwrap();
    assert!(cleanup_legacy_project_cache(project.path()).is_err());
    assert!(cache.join("keep").exists());
}
