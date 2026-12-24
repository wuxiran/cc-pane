//! Where per-project files live (docs/98).
//!
//! Three places, chosen by "does this still mean anything on another machine / for another
//! clone?":
//!
//! 1. `<project>/.ccpanes/` — **committed** repository intent (specs, workflow, config). Created
//!    through [`ensure_ccpanes_dir`], which also drops the `.ccpanes/.gitignore` guard.
//! 2. `<data_dir>/project-cache/<slug>-<hash>/` — **machine-local caches** (history blobs +
//!    index, journal, hook state, plan fallback …). They used to live in
//!    `<project>/.ccpanes/.cache/`, which floods cloud-sync clients (Synology Drive, iCloud,
//!    Dropbox, OneDrive) when the project sits in a synced folder: one workspace had ~28k
//!    history blobs. See [`machine_cache_dir`].
//! 3. `<project>/.ccpanes/.cache/` — kept only for the few entries that something running *in
//!    the project context* must reach by path (a CLI in WSL / over SSH / in a sandbox that only
//!    sees the project, Cursor reading a handoff file, adapter receipts that own artifacts inside
//!    the project). See [`PROJECT_RESIDENT_ENTRIES`]. Everything else found there is legacy:
//!    read as a fallback, never bulk-moved (moving would force-download every dataless cloud
//!    placeholder), and removable on explicit request via [`cleanup_legacy_project_cache`].
//!
//! Every writer goes through this module so no code path can quietly add a new entry.

#[path = "project_cache_links.rs"]
mod links;
pub(crate) use links::check_cache_dirs;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Serialize;
use tracing::debug;

pub const CCPANES_DIR: &str = ".ccpanes";
pub const CACHE_DIR: &str = ".cache";
const GITIGNORE_FILE: &str = ".gitignore";
const GITIGNORE_CONTENT: &str =
    "# Written by CC-Panes: machine-local caches never belong in the repository.\n.cache/\n";

/// Entries that stay inside `<project>/.ccpanes/.cache/` on purpose (exact names, or prefixes
/// ending in `-`). Keep in sync with the writers:
/// - `prompts` — long prompts are handed to the CLI as a path relative to the project
///   (`.ccpanes/.cache/prompts/<id>.md`); the CLI may run in WSL, on an SSH host or in a sandbox
///   that only allows the project dir. Self-cleaning: [`prune_stale_files`] on every write.
/// - `handoff-latest.md` — written by the agent (cursor-handoff skill) and read by Cursor via
///   `@.ccpanes/.cache/handoff-latest.md`; one file, overwritten each time.
/// - `antigravity-hooks.json`, `mcp-injected-*`, `skills-linked-*` — cc-cli-adapters receipts /
///   toggles describing artifacts that live in the project (`.omp/mcp.json`, skill links …).
///   They must travel with those artifacts (shared by dev / release instances), are one tiny
///   file per CLI and are owned by the adapters crate.
pub const PROJECT_RESIDENT_ENTRIES: &[&str] = &[
    "prompts",
    "handoff-latest.md",
    "antigravity-hooks.json",
    "mcp-injected-",
    "skills-linked-",
];

/// Externalised prompts older than this are pruned when a new one is written.
pub const PROMPT_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Legacy entries at most this large (per file) may be migrated by copy-then-delete.
const SMALL_ENTRY_MAX_BYTES: u64 = 1024 * 1024;
/// A legacy *folder* is only migrated when it holds at most this many plain files.
const SMALL_DIR_MAX_FILES: usize = 64;

// ============ <project>/.ccpanes (committed) ============

/// `<project>/.ccpanes`
pub fn ccpanes_dir(project_path: &Path) -> PathBuf {
    project_path.join(CCPANES_DIR)
}

/// Create `.ccpanes/` and drop the `.gitignore` guard if it is missing. Never overwrites a
/// user-edited `.gitignore`.
pub fn ensure_ccpanes_dir(project_path: &Path) -> io::Result<PathBuf> {
    let dir = ccpanes_dir(project_path);
    fs::create_dir_all(&dir)?;
    let gitignore = dir.join(GITIGNORE_FILE);
    if !gitignore.exists() {
        fs::write(&gitignore, GITIGNORE_CONTENT)?;
    }
    Ok(dir)
}

// ============ <project>/.ccpanes/.cache (project-resident + legacy) ============

/// `<project>/.ccpanes/.cache` — project-resident entries and legacy caches.
pub fn project_cache_dir(project_path: &Path) -> PathBuf {
    ccpanes_dir(project_path).join(CACHE_DIR)
}

/// Whether `name` (a direct child of `.ccpanes/.cache`) is meant to stay in the project.
pub fn is_project_resident_entry(name: &str) -> bool {
    PROJECT_RESIDENT_ENTRIES.iter().any(|entry| {
        if entry.ends_with('-') {
            name.starts_with(entry)
        } else {
            name == *entry
        }
    })
}

/// Create a project-resident folder entry (`prompts`) plus the `.gitignore` guard.
pub fn ensure_project_resident_subdir(project_path: &Path, name: &str) -> io::Result<PathBuf> {
    debug_assert!(
        is_project_resident_entry(name),
        "{name} is not project-resident"
    );
    check_cache_dirs(project_path)?;
    let dir = project_cache_dir(project_path).join(name);
    links::check_dir(&dir)?;
    ensure_ccpanes_dir(project_path)?;
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Remove plain files in `dir` whose mtime is older than `max_age`. Best-effort; returns the
/// number of files removed. Only looks at metadata, so it never materialises cloud placeholders.
pub fn prune_stale_files(dir: &Path, max_age: Duration) -> usize {
    if links::check_dir(dir).is_err() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let now = SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let stale = meta
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > max_age);
        if stale && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Whether `meta` describes a cloud-sync placeholder whose content is not on disk (macOS
/// `SF_DATALESS` — iCloud / File Provider clients such as Synology Drive, Dropbox, OneDrive;
/// Windows "recall on data access" / offline files). Reading such a file blocks until the sync
/// client downloads it, so legacy caches skip them instead of materialising them.
pub fn is_cloud_placeholder(meta: &fs::Metadata) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const SF_DATALESS: u32 = 0x4000_0000;
        meta.st_flags() & SF_DATALESS != 0
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        meta.file_attributes() & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
            != 0
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = meta;
        false
    }
}

/// Where a cache entry lived before it moved out of the project, newest layout first:
/// `.ccpanes/.cache/<name>` (0.12.10 – 0.13.12), then `.ccpanes/<name>` (pre-0.12.10).
pub fn legacy_entries(project_path: &Path, name: &str) -> [PathBuf; 2] {
    [
        project_cache_dir(project_path).join(name),
        ccpanes_dir(project_path).join(name),
    ]
}

/// The first legacy location that exists. Only stats, never reads content.
pub fn existing_legacy_entry(project_path: &Path, name: &str) -> Option<PathBuf> {
    legacy_entries(project_path, name)
        .into_iter()
        .find(|path| path.exists())
}

// ============ <data_dir>/project-cache/<key> (machine-local) ============

fn process_data_dir() -> PathBuf {
    #[cfg(test)]
    install_test_data_dir();
    cc_panes_paths::process_data_dir()
}

/// Unit tests must never write into the real `~/.cc-panes*`: give the whole test binary one
/// temp data dir (keys are per project path, and every test uses its own tempdir project).
#[cfg(test)]
fn install_test_data_dir() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if !cc_panes_paths::process_data_dir_is_set() {
            let dir = std::env::temp_dir()
                .join(format!("cc-panes-core-unit-tests-{}", std::process::id()));
            cc_panes_paths::set_process_data_dir(dir);
        }
    });
}

/// Register the data dir this process uses, so machine caches resolve under it (binaries call
/// this through [`crate::utils::AppPaths::install_as_process_data_dir`]; integration tests point
/// it at a temp dir). Processes that never call it (cli-hook, ctl) resolve the data dir from
/// `CC_PANES_DATA_DIR` / the build profile, which sessions inherit from the app.
pub fn set_machine_cache_data_dir(data_dir: impl Into<PathBuf>) {
    cc_panes_paths::set_process_data_dir(data_dir);
}

/// `<data_dir>/project-cache/<slug>-<hash>` for this process's data dir.
pub fn machine_cache_dir(project_path: &Path) -> PathBuf {
    cc_panes_paths::project_cache_dir_in(&process_data_dir(), project_path)
}

/// A named machine-local entry (`history`, `journal`, `cli-hooks.json`, `plans` …).
pub fn machine_cache_entry(project_path: &Path, name: &str) -> PathBuf {
    machine_cache_dir(project_path).join(name)
}

/// Create the machine cache dir and record the original project path for diagnostics/cleanup.
pub fn ensure_machine_cache_dir(project_path: &Path) -> io::Result<PathBuf> {
    ensure_machine_cache_dir_at(&machine_cache_dir(project_path), project_path)
}

fn ensure_machine_cache_dir_at(dir: &Path, project_path: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let marker = dir.join(cc_panes_paths::PROJECT_PATH_MARKER_FILE);
    if !marker.exists() {
        // Diagnostics only: failing to write it must not fail the caller.
        if let Err(error) = fs::write(&marker, format!("{}\n", project_path.display())) {
            debug!(%error, path = %marker.display(), "project-path marker not written");
        }
    }
    Ok(dir.to_path_buf())
}

/// Create a machine-local folder entry without touching any legacy copy (history: the legacy
/// database/blobs are read in place, see `history_file_repo::legacy`).
pub fn ensure_machine_cache_subdir(project_path: &Path, name: &str) -> io::Result<PathBuf> {
    let dir = ensure_machine_cache_dir(project_path)?.join(name);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Read-side resolution: the machine entry when it exists, else the first legacy location that
/// exists, else the machine entry. Does not create or move anything.
pub fn resolve_cache_entry(project_path: &Path, name: &str) -> PathBuf {
    resolve_entry_at(machine_cache_entry(project_path, name), project_path, name)
}

fn resolve_entry_at(target: PathBuf, project_path: &Path, name: &str) -> PathBuf {
    if target.exists() {
        return target;
    }
    existing_legacy_entry(project_path, name).unwrap_or(target)
}

/// Write-side resolution for a small entry (a json state file, the journal folder): returns
/// the machine entry path, first migrating a *small* legacy copy by copy-then-delete. Any IO
/// error during migration is logged at debug and ignored — the legacy copy stays where it is
/// and readers keep falling back to it.
pub fn prepare_cache_entry_for_write(project_path: &Path, name: &str) -> io::Result<PathBuf> {
    let dir = ensure_machine_cache_dir(project_path)?;
    let target = dir.join(name);
    migrate_small_legacy_entry(project_path, name, &target);
    Ok(target)
}

/// [`prepare_cache_entry_for_write`] for a folder entry: also creates the folder.
pub fn prepare_cache_subdir_for_write(project_path: &Path, name: &str) -> io::Result<PathBuf> {
    let dir = prepare_cache_entry_for_write(project_path, name)?;
    if name == "journal" && !dir.exists() {
        if let Some(old) = existing_legacy_entry(project_path, name) {
            seed_active_journal(&old, &dir)?;
        }
    }
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// 大目录不能整体迁移。仅复制索引和当前卷，成功后再让读端切换，旧目录保持原样。
fn seed_active_journal(old: &Path, target: &Path) -> io::Result<()> {
    let index = old.join("index.md");
    if !index.try_exists()? {
        return Ok(());
    }
    let mut files = vec![index];
    let mut latest = None;
    for entry in fs::read_dir(old)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(number) = name
            .to_str()
            .and_then(|s| s.strip_prefix("journal-"))
            .and_then(|s| s.strip_suffix(".md"))
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        if latest.as_ref().is_none_or(|(n, _)| *n < number) {
            latest = Some((number, entry.path()));
        }
    }
    if let Some((_, path)) = latest {
        files.push(path);
    }
    let staging = tempfile::tempdir_in(target.parent().expect("machine cache entry"))?;
    copy_files_into(&files, staging.path())?;
    fs::rename(staging.path(), target)
}

/// Migrate `name` from its legacy location into `target` when `target` is missing and the
/// legacy copy is small. Returns whether a migration happened.
pub fn migrate_small_legacy_entry(project_path: &Path, name: &str, target: &Path) -> bool {
    if target.exists() {
        return false;
    }
    let Some(legacy) = existing_legacy_entry(project_path, name) else {
        return false;
    };
    match migrate_small_entry(&legacy, target) {
        Ok(true) => true,
        Ok(false) => false,
        Err(error) => {
            debug!(
                %error,
                legacy = %legacy.display(),
                target = %target.display(),
                "legacy cache entry not migrated; reads keep falling back to it"
            );
            false
        }
    }
}

/// Copy `legacy` (a small file, or a folder of at most [`SMALL_DIR_MAX_FILES`] small files) to
/// `target`, then delete the legacy copy. `Ok(false)` when the entry is too large to migrate or
/// contains a cloud placeholder (copying would force a download; readers fall back instead).
/// On a copy error nothing is deleted and no partial target is left behind.
pub fn migrate_small_entry(legacy: &Path, target: &Path) -> io::Result<bool> {
    let meta = fs::symlink_metadata(legacy)?;
    let files = if meta.is_file() {
        if meta.len() >= SMALL_ENTRY_MAX_BYTES || is_cloud_placeholder(&meta) {
            return Ok(false);
        }
        None
    } else if meta.is_dir() {
        match small_dir_files(legacy)? {
            Some(files) => Some(files),
            None => return Ok(false),
        }
    } else {
        return Ok(false);
    };

    let staging = staging_path(target);
    let copied = match &files {
        None => fs::copy(legacy, &staging).map(|_| ()),
        Some(files) => copy_files_into(files, &staging),
    };
    if let Err(error) = copied.and_then(|()| fs::rename(&staging, target)) {
        let _ = fs::remove_dir_all(&staging).or_else(|_| fs::remove_file(&staging));
        return Err(error);
    }

    let removed = match &files {
        None => fs::remove_file(legacy),
        Some(_) => fs::remove_dir_all(legacy),
    };
    if let Err(error) = removed {
        // The machine copy now wins; a leftover legacy copy is harmless.
        debug!(%error, legacy = %legacy.display(), "legacy cache entry copied but not removed");
    }
    Ok(true)
}

fn staging_path(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    name.push(format!(".migrating-{}", std::process::id()));
    target.with_file_name(name)
}

fn small_dir_files(dir: &Path) -> io::Result<Option<Vec<PathBuf>>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if !meta.is_file() || meta.len() >= SMALL_ENTRY_MAX_BYTES || is_cloud_placeholder(&meta) {
            return Ok(None);
        }
        files.push(entry.path());
        if files.len() > SMALL_DIR_MAX_FILES {
            return Ok(None);
        }
    }
    Ok(Some(files))
}

fn copy_files_into(files: &[PathBuf], dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    for file in files {
        let name = file
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "file without a name"))?;
        fs::copy(file, dir.join(name))?;
    }
    Ok(())
}

// ============ explicit legacy cleanup ============

/// Result of [`cleanup_legacy_project_cache`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyCacheCleanup {
    pub removed_files: u64,
    pub freed_bytes: u64,
    pub failed_files: u64,
}

/// Delete the legacy caches under `<project>/.ccpanes/.cache/` (only that folder), keeping the
/// [`PROJECT_RESIDENT_ENTRIES`]. For an explicit user action. Individual failures are counted
/// and skipped; sizes come from `symlink_metadata`, so placeholders are never downloaded and
/// symlinks are removed, never followed.
pub fn cleanup_legacy_project_cache(project_path: &Path) -> io::Result<LegacyCacheCleanup> {
    check_cache_dirs(project_path)?;
    let cache = project_cache_dir(project_path);
    let mut report = LegacyCacheCleanup::default();
    match fs::symlink_metadata(&cache) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(report),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(report),
        Err(error) => return Err(error),
    }
    for entry in fs::read_dir(&cache)? {
        let Ok(entry) = entry else {
            report.failed_files += 1;
            continue;
        };
        if is_project_resident_entry(&entry.file_name().to_string_lossy()) {
            continue;
        }
        remove_tree(&entry.path(), &mut report);
    }
    // Drop the folder itself when nothing project-resident is left in it.
    let _ = fs::remove_dir(&cache);
    Ok(report)
}

fn remove_tree(path: &Path, report: &mut LegacyCacheCleanup) {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(_) => {
            report.failed_files += 1;
            return;
        }
    };
    if meta.is_dir() && !links::is_link(path, &meta) {
        match fs::read_dir(path) {
            Ok(entries) => {
                for entry in entries {
                    match entry {
                        Ok(entry) => remove_tree(&entry.path(), report),
                        Err(_) => report.failed_files += 1,
                    }
                }
            }
            Err(_) => report.failed_files += 1,
        }
        if let Err(error) = fs::remove_dir(path) {
            debug!(%error, path = %path.display(), "legacy cache folder not removed");
        }
        return;
    }
    match fs::remove_file(path) {
        Ok(()) => {
            report.removed_files += 1;
            report.freed_bytes += meta.len();
        }
        Err(error) => {
            debug!(%error, path = %path.display(), "legacy cache file not removed");
            report.failed_files += 1;
        }
    }
}

#[cfg(test)]
#[path = "project_dirs_tests.rs"]
mod tests;
