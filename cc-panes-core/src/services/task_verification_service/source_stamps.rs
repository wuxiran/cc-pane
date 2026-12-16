//! Fallback for lost change notifications. The kernel updates a file's ctime on
//! every write and programs cannot set it back, so comparing it shows an edit
//! that was reverted, without needing the events in between.
use super::observer::git_command;
use crate::utils::{output_with_timeout, AppResult};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Comparison {
    Unchanged,
    Changed,
    Inconclusive,
}

#[derive(PartialEq, Eq)]
struct Stamp {
    inode: u64,
    changed_at: (i64, i64),
}

struct Directory {
    stamp: Option<Stamp>,
    entries: BTreeSet<OsString>,
}

/// Every tracked or untracked, not ignored file, HEAD and refs, plus the
/// directories that contain them.
pub(super) struct SourceStamps {
    files: BTreeMap<PathBuf, Option<Stamp>>,
    directories: BTreeMap<PathBuf, Directory>,
}

impl SourceStamps {
    pub(super) fn capture(root: &Path) -> AppResult<Self> {
        let mut files = BTreeMap::new();
        let mut directories = BTreeMap::new();
        for path in source_paths(root)? {
            for parent in path.ancestors().skip(1) {
                if !directories.contains_key(parent) {
                    directories.insert(parent.to_path_buf(), directory(&root.join(parent))?);
                }
            }
            let stamp = stamp(&root.join(&path))?;
            files.insert(path, stamp);
        }
        files.insert(".git/HEAD".into(), stamp(&root.join(".git/HEAD"))?);
        stamp_tree(root, Path::new(".git/refs"), &mut files)?;
        Ok(Self { files, directories })
    }

    pub(super) fn compare(&self, now: &Self) -> Comparison {
        if self.files != now.files {
            return Comparison::Changed;
        }
        for (path, before) in &self.directories {
            let Some(after) = now.directories.get(path) else {
                return Comparison::Changed;
            };
            // The set of source files is the same, so an entry that appeared or
            // disappeared is ignored output and explains the new directory time.
            // Without one, a source file may have been created and removed.
            if before.stamp != after.stamp && before.entries == after.entries {
                return Comparison::Inconclusive;
            }
        }
        Comparison::Unchanged
    }
}

fn source_paths(root: &Path) -> AppResult<BTreeSet<PathBuf>> {
    let output = output_with_timeout(
        git_command(root).args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ]),
        Duration::from_secs(10),
    )?;
    if !output.status.success() {
        return Err("Cannot list source files for verification".into());
    }
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(OsStr::from_bytes(path)))
        .collect())
}

/// `None` means the path does not exist, e.g. a tracked file deleted on disk.
fn stamp(path: &Path) -> AppResult<Option<Stamp>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(Stamp {
            inode: metadata.ino(),
            changed_at: (metadata.ctime(), metadata.ctime_nsec()),
        })),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

fn directory(path: &Path) -> AppResult<Directory> {
    let stamp = stamp(path)?;
    let mut entries = BTreeSet::new();
    if stamp.is_some() {
        for entry in fs::read_dir(path)? {
            entries.insert(entry?.file_name());
        }
    }
    Ok(Directory { stamp, entries })
}

fn stamp_tree(
    root: &Path,
    path: &Path,
    files: &mut BTreeMap<PathBuf, Option<Stamp>>,
) -> AppResult<()> {
    let absolute = root.join(path);
    files.insert(path.to_path_buf(), stamp(&absolute)?);
    if fs::symlink_metadata(&absolute).is_ok_and(|metadata| metadata.is_dir()) {
        for entry in fs::read_dir(&absolute)? {
            stamp_tree(root, &path.join(entry?.file_name()), files)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "source_stamps_tests.rs"]
mod tests;
