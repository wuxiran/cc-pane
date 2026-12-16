use super::*;
use tempfile::TempDir;

#[test]
fn ensure_dirs_write_gitignore_once_and_keep_user_edits() {
    let tmp = TempDir::new().unwrap();
    let cache = ensure_cache_dir(tmp.path()).unwrap();
    assert!(cache.is_dir());
    let gitignore = ccpanes_dir(tmp.path()).join(".gitignore");
    assert!(fs::read_to_string(&gitignore).unwrap().contains(".cache/"));

    fs::write(&gitignore, "custom\n").unwrap();
    ensure_ccpanes_dir(tmp.path()).unwrap();
    assert_eq!(fs::read_to_string(&gitignore).unwrap(), "custom\n");
}

#[test]
fn ensure_cache_entry_migrates_legacy_folder_once() {
    let tmp = TempDir::new().unwrap();
    let legacy = legacy_entry(tmp.path(), "history");
    fs::create_dir_all(legacy.join("blobs")).unwrap();
    fs::write(legacy.join("history.db"), b"db").unwrap();

    let target = ensure_cache_entry(tmp.path(), "history").unwrap();
    assert_eq!(target, cache_entry(tmp.path(), "history"));
    assert!(target.join("history.db").is_file());
    assert!(target.join("blobs").is_dir());
    assert!(!legacy.exists());

    // 再跑一次：目标已存在，不再动
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("stray"), b"x").unwrap();
    ensure_cache_entry(tmp.path(), "history").unwrap();
    assert!(legacy.join("stray").is_file());
}

#[test]
fn resolve_prefers_cache_then_legacy_then_cache_path() {
    let tmp = TempDir::new().unwrap();
    let fresh = resolve_cache_entry(tmp.path(), "models");
    assert_eq!(fresh, cache_entry(tmp.path(), "models"));

    fs::create_dir_all(legacy_entry(tmp.path(), "models")).unwrap();
    assert_eq!(
        resolve_cache_entry(tmp.path(), "models"),
        legacy_entry(tmp.path(), "models")
    );

    fs::create_dir_all(cache_entry(tmp.path(), "models")).unwrap();
    assert_eq!(
        resolve_cache_entry(tmp.path(), "models"),
        cache_entry(tmp.path(), "models")
    );
}
