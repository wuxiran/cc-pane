//! 只读扫描：找出可清理目录并归到所属项目，不计算大小（大小由前端逐个取，边算边显示）。
use super::rules::{self, Match};
use super::usage::modified_ms;
use crate::models::disk_cleanup::{DiskArtifactCategory, DiskScanRoot};
use crate::services::WorktreeService;
use crate::utils::{output_with_timeout, GIT_LOCAL_TIMEOUT};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

const MAX_DEPTH: usize = 12;
const MAX_WORKERS: usize = 8;

#[derive(Debug, Clone)]
pub(super) struct Found {
    pub path: PathBuf,
    pub linked_from: Option<PathBuf>,
    pub location: PathBuf,
    /// 归属：主仓库，或共享编译目录所在的文件夹。
    pub owner: PathBuf,
    pub shared: bool,
    pub kind: Match,
}

#[derive(Default)]
pub(super) struct ScanResult {
    pub found: BTreeMap<PathBuf, Found>,
    /// 工作副本 → 源码最近改动时间。
    pub active: HashMap<PathBuf, u64>,
}

#[derive(Default)]
struct Walked {
    found: Vec<Found>,
    active: HashMap<PathBuf, u64>,
    /// （`.cargo/config.toml` 指定的编译目录, 主仓库）
    cargo_dirs: Vec<(PathBuf, PathBuf)>,
}

pub(super) fn scan(roots: &[DiskScanRoot]) -> ScanResult {
    let roots = expand_roots(roots);
    let all = roots.keys().cloned().collect::<HashSet<_>>();
    let queue = Mutex::new(roots.iter().collect::<Vec<_>>());
    let merged = Mutex::new(Walked::default());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(MAX_WORKERS));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let Some((root, registered)) = queue.lock().expect("scan queue").pop() else {
                    return;
                };
                let walked = walk(root, *registered, &all);
                let mut merged = merged.lock().expect("scan result");
                merged.found.extend(walked.found);
                merged.cargo_dirs.extend(walked.cargo_dirs);
                for (location, at) in walked.active {
                    let newest = merged.active.entry(location).or_default();
                    *newest = (*newest).max(at);
                }
            });
        }
    });
    let walked = merged.into_inner().expect("scan result");
    let mut found = BTreeMap::new();
    for item in walked.found {
        found.entry(item.path.clone()).or_insert(item);
    }
    add_external_cargo_targets(&mut found, walked.cargo_dirs, &roots);
    ScanResult {
        found,
        active: walked.active,
    }
}

/// 在 is_dir、canonicalize 或 git 枚举之前排除 UNC，避免唤醒 WSL。
pub(super) fn is_local_path(path: &str) -> bool {
    !path.starts_with(r"\\") && !(cfg!(windows) && path.starts_with("//"))
}

/// 起点去重并补上 worktree。家目录及其上级不扫：太大，还会触发 macOS 的隐私弹窗。
fn expand_roots(roots: &[DiskScanRoot]) -> BTreeMap<PathBuf, bool> {
    let mut expanded = BTreeMap::new();
    let mut add = |path: &str, registered: bool| {
        if !is_local_path(path) {
            return false;
        }
        if let Some(path) = real_dir(Path::new(path)).filter(|path| !is_too_broad(path)) {
            *expanded.entry(path).or_default() |= registered;
            return true;
        }
        false
    };
    for root in roots {
        if add(&root.path, root.registered) && root.registered {
            // 不是 git 仓库时没有 worktree，扫目录本身就够了。
            for worktree in WorktreeService::new()
                .list_worktrees(&root.path)
                .unwrap_or_default()
            {
                add(&worktree.path, true);
            }
        }
    }
    expanded
}

fn real_dir(path: &Path) -> Option<PathBuf> {
    dunce::canonicalize(path).ok().filter(|path| path.is_dir())
}

fn is_too_broad(path: &Path) -> bool {
    path.parent().is_none()
        || dirs::home_dir()
            .and_then(|home| real_dir(&home))
            .is_some_and(|home| home.starts_with(path))
}

/// `.git` 是文件时说明这是 worktree，沿它找到主仓库。
fn main_repository(git_root: &Path) -> PathBuf {
    let main = || {
        let text = fs::read_to_string(git_root.join(".git")).ok()?;
        let target = text.trim().strip_prefix("gitdir:")?.trim();
        let git_dir = Path::new(target)
            .ancestors()
            .find(|dir| dir.file_name().is_some_and(|name| name == ".git"))?;
        real_dir(git_dir.parent()?)
    };
    main().unwrap_or_else(|| git_root.to_path_buf())
}

#[derive(Clone)]
struct Owner {
    location: PathBuf,
    main: PathBuf,
}

impl Owner {
    fn git(root: &Path) -> Self {
        Self {
            location: root.to_path_buf(),
            main: main_repository(root),
        }
    }

    fn plain(root: &Path) -> Self {
        Self {
            location: root.to_path_buf(),
            main: root.to_path_buf(),
        }
    }
}

fn walk(root: &Path, registered: bool, roots: &HashSet<PathBuf>) -> Walked {
    let mut walked = Walked::default();
    let owner = root
        .ancestors()
        .take_while(|dir| !is_too_broad(dir))
        .find(|dir| dir.join(".git").exists())
        .map(Owner::git)
        .or_else(|| registered.then(|| Owner::plain(root)));
    let mut stack = vec![(root.to_path_buf(), owner, 0)];
    while let Some((dir, owner, depth)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut files = Vec::new();
        let mut dirs = Vec::new();
        let mut newest = 0;
        let mut owner = owner;
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".git" {
                owner = Some(Owner::git(&dir));
            } else if kind.is_dir() {
                dirs.push((name, entry.path()));
            } else if kind.is_file() {
                newest = newest.max(
                    entry
                        .metadata()
                        .ok()
                        .and_then(|m| modified_ms(&m))
                        .unwrap_or(0),
                );
                files.push(name);
            }
        }
        let here = owner.clone().unwrap_or_else(|| Owner::plain(&dir));
        let active = walked.active.entry(here.location.clone()).or_default();
        *active = (*active).max(newest);
        for (name, path) in dirs {
            if let Some(kind) = rules::classify_with(&path, &files) {
                if !is_tracked(&path) {
                    walked.found.push(Found {
                        path,
                        linked_from: None,
                        location: here.location.clone(),
                        owner: here.main.clone(),
                        shared: false,
                        kind,
                    });
                }
                continue;
            }
            if name == ".cargo" {
                walked.cargo_dirs.extend(
                    configured_targets(&dir, &path)
                        .into_iter()
                        .map(|target| (target, here.main.clone())),
                );
            }
            if !name.starts_with('.') && depth < MAX_DEPTH && !roots.contains(&path) {
                stack.push((path, owner.clone(), depth + 1));
            }
        }
    }
    walked
}

fn configured_targets(base: &Path, cargo_dir: &Path) -> Vec<PathBuf> {
    ["config.toml", "config"]
        .iter()
        .find_map(|name| fs::read_to_string(cargo_dir.join(name)).ok())
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|config| {
            let build = config.get("build")?.as_table()?.clone();
            Some(
                ["target-dir", "build-dir"]
                    .iter()
                    .filter_map(|key| Some(base.join(build.get(*key)?.as_str()?)))
                    .collect(),
            )
        })
        .unwrap_or_default()
}

/// 仓库外的 cargo 目录：先认配置里写明的，再看项目旁边那些没人认领的。
fn add_external_cargo_targets(
    found: &mut BTreeMap<PathBuf, Found>,
    configured: Vec<(PathBuf, PathBuf)>,
    roots: &BTreeMap<PathBuf, bool>,
) {
    let mut add = |candidate: PathBuf, owner: PathBuf, shared: bool| {
        let Some(path) = real_dir(&candidate).filter(|path| rules::is_tagged_cargo_target(path))
        else {
            return;
        };
        let linked = fs::symlink_metadata(&candidate).is_ok_and(|meta| meta.is_symlink());
        found.entry(path.clone()).or_insert_with(|| Found {
            path,
            linked_from: linked.then(|| normalized(&candidate)),
            location: owner.clone(),
            owner,
            shared,
            kind: Match {
                tool: rules::CARGO,
                category: crate::models::disk_cleanup::DiskArtifactCategory::Build,
            },
        });
    };
    for (target, main) in configured {
        add(target, main, false);
    }
    let parents = roots
        .iter()
        .filter(|(_, registered)| **registered)
        .filter_map(|(root, _)| root.parent())
        .filter(|parent| !is_too_broad(parent))
        .collect::<HashSet<_>>();
    for parent in parents {
        for entry in fs::read_dir(parent).into_iter().flatten().flatten() {
            add(entry.path(), parent.to_path_buf(), true);
        }
    }
}

/// `/a/repo/../target` → `/a/target`，但不解开最后一级链接。
fn normalized(path: &Path) -> PathBuf {
    match (path.parent().and_then(real_dir), path.file_name()) {
        (Some(parent), Some(name)) => parent.join(name),
        _ => path.to_path_buf(),
    }
}

/// 有文件被 git 跟踪就不是垃圾。查不出来（超时、git 不可用）时按已跟踪处理。
pub(super) fn is_tracked(path: &Path) -> bool {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return true;
    };
    if !parent.ancestors().any(|dir| dir.join(".git").exists()) {
        return false;
    }
    match output_with_timeout(
        Command::new("git")
            .args(["ls-files", "--"])
            .arg(name)
            .current_dir(parent),
        GIT_LOCAL_TIMEOUT,
    ) {
        Ok(output) => !output.status.success() || !output.stdout.is_empty(),
        Err(_) => true,
    }
}

pub(super) fn project_paths<'a>(paths: impl Iterator<Item = &'a String>) -> Vec<PathBuf> {
    paths
        .filter(|path| is_local_path(path))
        .filter_map(|path| real_dir(Path::new(path)))
        .collect()
}

pub(super) fn safe_tree(found: &Found, projects: &[PathBuf]) -> bool {
    if projects
        .iter()
        .any(|project| project.starts_with(&found.path))
    {
        return false;
    }
    // 构建工具会在产物中自行检出仓库（如 SwiftPM .build/checkouts）。
    // 仅对依赖目录递归检查独立仓库，跳过大体积构建产物和缓存。
    if found.kind.category != DiskArtifactCategory::Dependencies {
        return true;
    }
    let mut stack = vec![found.path.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(dir) else {
            return false;
        };
        for entry in entries {
            let Ok(entry) = entry else { return false };
            if entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case(".git")
            {
                return false;
            }
            let Ok(kind) = entry.file_type() else {
                return false;
            };
            if kind.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    true
}
