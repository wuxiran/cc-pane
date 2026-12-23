//! 目录占用统计与「是否正被进程使用」。
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub(super) fn modified_ms(meta: &fs::Metadata) -> Option<u64> {
    let since = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(since.as_millis() as u64)
}

/// 真实占用的磁盘空间 + 最近修改时间。不跟随符号链接。
pub(super) fn measure(paths: Vec<PathBuf>) -> (u64, Option<u64>) {
    let mut stack = paths;
    let mut linked = HashSet::new();
    let mut total = 0;
    let mut newest = None;
    while let Some(path) = stack.pop() {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        total += allocated_bytes(&meta, &mut linked);
        if meta.is_dir() {
            if let Ok(entries) = fs::read_dir(&path) {
                stack.extend(entries.flatten().map(|entry| entry.path()));
            }
        } else {
            newest = newest.max(modified_ms(&meta));
        }
    }
    (total, newest)
}

/// cargo 大量使用硬链接，按 (设备, inode) 去重，否则会虚高近一倍。
#[cfg(unix)]
fn allocated_bytes(meta: &fs::Metadata, linked: &mut HashSet<(u64, u64)>) -> u64 {
    use std::os::unix::fs::MetadataExt;
    if !meta.is_dir() && meta.nlink() > 1 && !linked.insert((meta.dev(), meta.ino())) {
        return 0;
    }
    meta.blocks() * 512
}

#[cfg(not(unix))]
fn allocated_bytes(meta: &fs::Metadata, _linked: &mut HashSet<(u64, u64)>) -> u64 {
    if meta.is_dir() {
        0
    } else {
        meta.len()
    }
}

/// 某一刻的进程快照：每个进程的程序文件、工作目录、命令行里提到的路径。
pub(super) struct ProcessSnapshot {
    processes: Vec<(String, Vec<PathBuf>)>,
}

impl ProcessSnapshot {
    pub fn take() -> Self {
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_exe(UpdateKind::Always)
                .with_cwd(UpdateKind::Always)
                .with_cmd(UpdateKind::Always),
        );
        let processes = system
            .processes()
            .values()
            .map(|process| {
                let cwd = process.cwd();
                let paths = process
                    .cmd()
                    .iter()
                    .filter_map(|arg| argument_path(&arg.to_string_lossy()))
                    .chain(process.exe().map(Path::to_path_buf))
                    .map(|path| real_path(cwd, &path))
                    .chain(cwd.map(|cwd| real_path(None, cwd)))
                    .collect();
                (process.name().to_string_lossy().into_owned(), paths)
            })
            .collect();
        Self { processes }
    }

    pub fn user_of(&self, dir: &Path) -> Option<String> {
        self.processes
            .iter()
            .find(|(_, paths)| paths.iter().any(|path| path.starts_with(dir)))
            .map(|(name, _)| name.clone())
    }
}

/// `--out-dir=/x/target/debug`、`-L dependency=../target` 这类参数里的路径部分。
pub(super) fn argument_path(arg: &str) -> Option<PathBuf> {
    let value = arg.rsplit_once('=').map_or(arg, |(_, value)| value);
    value.contains(['/', '\\']).then(|| PathBuf::from(value))
}

/// 系统报上来的是启动时的写法，常带 `..` 和符号链接（cargo 就是这样启动程序的），
/// 不还原就会和真实路径对不上，把正在用的目录误判成空闲。
/// 还没生成的输出文件取最近一级存在的上级目录。
pub(super) fn real_path(cwd: Option<&Path>, path: &Path) -> PathBuf {
    let absolute = cwd.map_or_else(|| path.to_path_buf(), |cwd| cwd.join(path));
    absolute
        .ancestors()
        .find_map(|dir| dunce::canonicalize(dir).ok())
        .unwrap_or(absolute)
}
