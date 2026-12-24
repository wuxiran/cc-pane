//! 磁盘清理：扫描 → 逐个测量 → 清理。
//!
//! 清理是永久删除（进废纸篓不会释放空间），所以动手前全部重新核对一遍：
//! 必须出现在最近的扫描结果里、仍符合识别规则、没有被 git 跟踪、没有进程在用。
mod footprint;
mod rules;
mod scan;
mod usage;

use crate::models::disk_cleanup::{
    DiskArtifact, DiskArtifactUsage, DiskCleanOutcome, DiskCleanupReport, DiskProject,
    DiskScanRoot, DiskVolume,
};
use footprint::{freed_together, Footprint, Removed};
use parking_lot::Mutex;
use scan::Found;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use sysinfo::Disks;
use usage::ProcessSnapshot;

#[derive(Default)]
pub struct DiskCleanupService {
    known: Mutex<HashMap<PathBuf, Found>>,
    space: Mutex<Space>,
}

/// 最近一次扫描量到的占用，用来回答「这些一起删能腾多少」。
#[derive(Default)]
struct Space {
    measured: HashMap<PathBuf, Footprint>,
    removed: Removed,
}

impl DiskCleanupService {
    pub fn new() -> Self {
        Self::default()
    }

    /// `names`：项目路径 → 用户起的名字。
    pub fn scan(
        &self,
        roots: &[DiskScanRoot],
        names: &HashMap<String, String>,
    ) -> DiskCleanupReport {
        self.scan_protected(roots, names, &[])
    }

    pub fn scan_protected(
        &self,
        roots: &[DiskScanRoot],
        names: &HashMap<String, String>,
        projects: &[String],
    ) -> DiskCleanupReport {
        let registered = roots
            .iter()
            .filter(|root| root.registered)
            .map(|root| &root.path);
        let protected = scan::project_paths(registered.chain(projects));
        let mut result = scan::scan(roots);
        result
            .found
            .retain(|path, _| scan::safe_tree(path, &protected));
        let volumes = volumes();
        let processes = ProcessSnapshot::take();
        let mut projects = BTreeMap::<PathBuf, DiskProject>::new();
        for found in result.found.values() {
            let project = projects
                .entry(found.owner.clone())
                .or_insert_with(|| DiskProject {
                    path: text(&found.owner),
                    name: display_name(&found.owner, names),
                    shared: found.shared,
                    artifacts: Vec::new(),
                });
            project.shared &= found.shared;
            project.artifacts.push(DiskArtifact {
                path: text(&found.path),
                linked_from: found.linked_from.as_deref().map(text),
                location: text(&found.location),
                tool: found.kind.tool.to_string(),
                category: found.kind.category,
                volume: volume_of(&found.path, &volumes),
                project_active_ms: result
                    .active
                    .get(&found.location)
                    .copied()
                    .filter(|_| found.path.starts_with(&found.location) && !found.shared),
                in_use_by: processes.user_of(&found.path),
            });
        }
        *self.space.lock() = Space::default();
        *self.known.lock() = result.found.into_iter().collect();
        DiskCleanupReport {
            projects: projects.into_values().collect(),
            volumes,
        }
    }

    pub fn measure(&self, path: &str) -> Result<DiskArtifactUsage, String> {
        let found = self
            .known(path)
            .ok_or_else(|| "Scan again before measuring this folder".to_string())?;
        let (entries, kept) = rules::split_entries(&found.path, found.kind.tool)
            .map_err(|error| error.to_string())?;
        let footprint = Footprint::measure(entries);
        let mut space = self.space.lock();
        let usage = DiskArtifactUsage {
            size_bytes: freed_together([&footprint], &space.removed),
            shared_bytes: footprint.shared_bytes(&space.removed),
            modified_ms: footprint.modified_ms,
            kept,
        };
        space.measured.insert(found.path, footprint);
        Ok(usage)
    }

    /// 每组目录一起清理能腾出多少。逐个相加会漏掉它们互相共用的部分。
    pub fn estimate(&self, groups: &[Vec<String>]) -> Vec<u64> {
        let space = self.space.lock();
        groups
            .iter()
            .map(|paths| {
                let footprints = paths
                    .iter()
                    .collect::<HashSet<_>>()
                    .into_iter()
                    .filter_map(|path| space.measured.get(Path::new(path)));
                freed_together(footprints, &space.removed)
            })
            .collect()
    }

    pub fn clean(&self, path: &str) -> DiskCleanOutcome {
        self.clean_protected(path, &[])
    }

    pub fn clean_protected(&self, path: &str, projects: &[String]) -> DiskCleanOutcome {
        let Some(found) = self.known(path).filter(still_cleanable) else {
            return DiskCleanOutcome::NotCleanable;
        };
        if let Some(process) = ProcessSnapshot::take().user_of(&found.path) {
            return DiskCleanOutcome::InUse { process };
        }
        if !scan::safe_tree(&found.path, &scan::project_paths(projects.iter())) {
            return DiskCleanOutcome::NotCleanable;
        }
        match remove(&found) {
            Ok(()) => {
                let mut space = self.space.lock();
                let footprint = space.measured.remove(&found.path).unwrap_or_default();
                let freed_bytes = freed_together([&footprint], &space.removed);
                space.removed.add(&footprint);
                DiskCleanOutcome::Cleaned { freed_bytes }
            }
            Err(error) => DiskCleanOutcome::Failed {
                detail: error.to_string(),
            },
        }
    }

    pub fn volumes(&self) -> Vec<DiskVolume> {
        volumes()
    }

    /// 家目录和这些路径所在的磁盘。只看相关的盘：安装镜像这类挂载永远是「满」的。
    pub fn volumes_of(&self, paths: &[String]) -> Vec<DiskVolume> {
        let mut volumes = volumes();
        let used = paths
            .iter()
            .filter(|path| !path.starts_with(r"\\"))
            .map(PathBuf::from)
            .chain(dirs::home_dir())
            .filter_map(|path| dunce::canonicalize(path).ok())
            .filter_map(|path| volume_of(&path, &volumes))
            .collect::<HashSet<_>>();
        volumes.retain(|volume| used.contains(&volume.mount));
        volumes
    }

    fn known(&self, path: &str) -> Option<Found> {
        self.known.lock().get(Path::new(path)).cloned()
    }
}

fn still_cleanable(found: &Found) -> bool {
    let real = fs::symlink_metadata(&found.path).is_ok_and(|meta| meta.is_dir())
        && dunce::canonicalize(&found.path).is_ok_and(|path| path == found.path);
    real && rules::classify(&found.path).is_some_and(|kind| kind.tool == found.kind.tool)
        && !scan::is_tracked(&found.path)
}

fn remove(found: &Found) -> std::io::Result<()> {
    let (entries, kept) = rules::split_entries(&found.path, found.kind.tool)?;
    for entry in entries {
        if fs::symlink_metadata(&entry)?.is_dir() {
            fs::remove_dir_all(&entry)?;
        } else {
            fs::remove_file(&entry)?;
        }
    }
    // 有链接指过来、或里面还有别的东西时留下目录和 cargo 标记，下次照常使用、照常识别。
    if found.kind.tool == rules::CARGO && found.linked_from.is_none() && kept.is_empty() {
        // Cargo.toml 旁的 target 即使没有标记也能被识别。
        match fs::remove_file(found.path.join(rules::CACHE_TAG)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        // 只删空目录：核对之后又有东西写进来就留着。
        fs::remove_dir(&found.path)?;
    }
    Ok(())
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn display_name(path: &Path, names: &HashMap<String, String>) -> String {
    names.get(&text(path)).cloned().unwrap_or_else(|| {
        path.file_name()
            .map_or_else(|| text(path), |name| name.to_string_lossy().into_owned())
    })
}

fn volumes() -> Vec<DiskVolume> {
    Disks::new_with_refreshed_list()
        .iter()
        .map(|disk| DiskVolume {
            mount: text(disk.mount_point()),
            name: disk.name().to_string_lossy().into_owned(),
            total_bytes: disk.total_space(),
            available_bytes: disk.available_space(),
        })
        .collect()
}

fn volume_of(path: &Path, volumes: &[DiskVolume]) -> Option<String> {
    volumes
        .iter()
        .filter(|volume| path.starts_with(&volume.mount))
        .max_by_key(|volume| volume.mount.len())
        .map(|volume| volume.mount.clone())
}

#[cfg(test)]
mod tests;
