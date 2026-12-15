//! SQLite file identity checks shared by the daemon and companion web service.
use std::path::{Path, PathBuf};

/// 两个路径是否指向同一个文件：两者都存在时比文件身份，硬链接也算；否则解析符号链接和
/// `..`（文件不存在时按父目录解析）后比较。
///
/// **Unix 上绝不打开文件**（Codex S2b 第二轮 CRITICAL）：随附连接打开之后还会用它比较
/// data.db，而 POSIX 记录锁按进程计，关闭本进程对 data.db 的**任何** fd 都会丢掉 SQLite
/// 连接持有的锁（sqlite.org/howtocorrupt.html §2.2），桌面就可能在随附连接还活着时
/// checkpoint 并删掉 `-wal`。所以 Unix 上只用 `stat`（`std::fs::metadata`）比 (dev, inode)。
/// Windows 的锁（`LockFileEx`）按句柄计，没有这个问题，用 `same-file` 比（卷序列号, 文件索引）。
pub fn same_file(a: &Path, b: &Path) -> bool {
    if let Some(same) = same_identity(a, b) {
        return same;
    }
    match (resolve_path(a), resolve_path(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// 两者都存在时按文件身份比较；任一不存在（或取不到身份）时 `None`。
#[cfg(unix)]
pub fn same_identity(a: &Path, b: &Path) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    let (ma, mb) = (std::fs::metadata(a).ok()?, std::fs::metadata(b).ok()?);
    Some(ma.dev() == mb.dev() && ma.ino() == mb.ino())
}

#[cfg(windows)]
pub fn same_identity(a: &Path, b: &Path) -> Option<bool> {
    same_file::is_same_file(a, b).ok()
}

#[cfg(not(any(unix, windows)))]
pub fn same_identity(_a: &Path, _b: &Path) -> Option<bool> {
    None
}

fn resolve_path(path: &Path) -> Option<PathBuf> {
    if let Ok(real) = std::fs::canonicalize(path) {
        return Some(real);
    }
    let parent = std::fs::canonicalize(path.parent()?).ok()?;
    Some(parent.join(path.file_name()?))
}

/// SQLite 会不会把这个文件名当成 URI：`MemoryDatabase::new` 用 `Connection::open`，
/// 默认开着 URI 解析，`file:` 开头的名字会被解析成 URI（可以指向 data.db 本身），
/// 文件系统层面的比较对它无效，所以随附模式下直接拒绝。
fn is_sqlite_uri(path: &Path) -> bool {
    let text = path.to_string_lossy();
    text.get(..5)
        .is_some_and(|head| head.eq_ignore_ascii_case("file:"))
}

/// A follower must never initialize the memory schema in the main database,
/// nor mistake SQLite's volatile special names for durable storage.
pub(crate) fn check_memory_path(memory: &Path, main: &Path) -> Result<(), String> {
    if memory.as_os_str().is_empty() || memory == Path::new(":memory:") || is_sqlite_uri(memory) {
        return Err("memory database requires a plain file path in follower mode".into());
    }
    // MemoryDatabase creates missing directories before opening SQLite. Do
    // that here first so a previously missing parent cannot hide a ../ alias.
    if let Some(parent) = memory.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut reserved = main.as_os_str().to_os_string();
        reserved.push(suffix);
        if same_file(memory, Path::new(&reserved)) {
            return Err("memory database overlaps the main SQLite database".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follower_memory_path_must_be_distinct_and_persistent() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("data.db");
        std::fs::write(&main, b"sample").unwrap();
        let hard = dir.path().join("hard.db");
        std::fs::hard_link(&main, &hard).unwrap();
        for path in [
            main.clone(),
            dir.path().join("missing/../data.db"),
            hard,
            dir.path().join("data.db-wal"),
            dir.path().join("data.db-shm"),
            dir.path().join("data.db-journal"),
            PathBuf::from("file::memory:?cache=shared"),
            PathBuf::from("FILE:alias"),
            PathBuf::from(":memory:"),
            PathBuf::new(),
        ] {
            assert!(check_memory_path(&path, &main).is_err(), "{path:?}");
        }
        #[cfg(unix)]
        {
            let symlink = dir.path().join("link.db");
            std::os::unix::fs::symlink(&main, &symlink).unwrap();
            assert!(check_memory_path(&symlink, &main).is_err());
        }
        let memory = dir.path().join("memory.db");
        assert!(check_memory_path(&memory, &main).is_ok());
        assert!(!memory.exists());
    }

    #[test]
    fn read_only_memory_fallback_does_not_accept_direct_mutations() {
        let service = crate::services::MemoryService::empty_read_only().unwrap();
        assert!(service.delete("missing").is_err());
        assert!(service.stats(None, None).is_ok());
    }
}
