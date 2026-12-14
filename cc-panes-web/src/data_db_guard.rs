//! 文件类路由不碰 cc-panes 自己的 data.db（docs/123「第二轮之后仍留给 S10」）。
//!
//! 文件浏览、读写文件、本地历史这类通用文件路由由用户给路径。路径若落到数据目录下的
//! `data.db`、`data.db-wal`、`data.db-shm`、`data.db-journal`（直接写、经符号链接、`..`、
//! 大小写不同的写法、硬链接），本进程就会打开再关闭这个文件——POSIX 记录锁按进程计，
//! 关掉本进程对 data.db 的**任何** fd 都会丢掉 SQLite 连接持有的锁
//! （sqlite.org/howtocorrupt.html §2.2）。所以这些路由在动文件之前先问 [`DataDbGuard`]，
//! 命中时回 `403`。
//!
//! 判定本身**绝不打开目标文件**（Unix 上只用 `lstat` / `stat` / `readlink`，身份比较复用
//! [`crate::db_open::same_identity`] 的 (dev, inode)）。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::StatusCode;

/// 数据目录下受保护的文件名（比较时不分大小写）。
pub const DATA_DB_FILE_NAMES: [&str; 4] =
    ["data.db", "data.db-wal", "data.db-shm", "data.db-journal"];

/// 错误文本前缀，客户端可据此识别。
pub const PROTECTED_DATA_DB_CODE: &str = "PROTECTED_DATA_DB";

/// 符号链接最多跟几跳（与常见内核的 `MAXSYMLINKS` 同级）。
const MAX_SYMLINK_HOPS: usize = 40;

/// 数据目录下的 data.db 系列文件。默认（测试、未配置）不保护任何路径。
#[derive(Clone, Default)]
pub struct DataDbGuard {
    data_dir: Option<Arc<PathBuf>>,
}

impl DataDbGuard {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: Some(Arc::new(data_dir.into())),
        }
    }

    /// `path` 是否就是（或经符号链接、硬链接、`..`、大小写变体指向）数据目录下的 data.db 系列文件。
    pub fn is_data_db_file(&self, path: &Path) -> bool {
        let Some(data_dir) = self.data_dir.as_deref() else {
            return false;
        };
        let mut current = path.to_path_buf();
        for _ in 0..MAX_SYMLINK_HOPS {
            if names_a_data_db_file(data_dir, &current) {
                return true;
            }
            // 末级是符号链接（包括悬空的）时手动跟一跳：悬空链接经写入会**新建**目标文件。
            match std::fs::symlink_metadata(&current) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    let Ok(target) = std::fs::read_link(&current) else {
                        return false;
                    };
                    current = if target.is_absolute() {
                        target
                    } else {
                        parent_of(&current).join(target)
                    };
                }
                _ => return false,
            }
        }
        // 链接环或过深：按受保护处理，宁可拒绝。
        true
    }

    /// `path` 本身是 data.db 系列文件，或是一个包含数据目录的目录（复制、移动、删除、
    /// 重命名整个目录树时会连带 data.db）。
    pub fn touches_data_db(&self, path: &Path) -> bool {
        if self.is_data_db_file(path) {
            return true;
        }
        let Some(data_dir) = self.data_dir.as_deref() else {
            return false;
        };
        if !std::fs::metadata(path).is_ok_and(|meta| meta.is_dir()) {
            return false;
        }
        data_dir
            .ancestors()
            .any(|ancestor| crate::db_open::same_identity(ancestor, path) == Some(true))
    }

    /// 文件路由入口：`path` 是 data.db 系列文件时回 `403`。
    pub fn check_file(&self, path: &Path) -> Result<(), (StatusCode, String)> {
        if self.is_data_db_file(path) {
            return Err(refused(path));
        }
        Ok(())
    }

    /// 复制 / 移动 / 删除 / 重命名的源：本身是 data.db 系列文件、或包含数据目录时回 `403`。
    pub fn check_tree(&self, path: &Path) -> Result<(), (StatusCode, String)> {
        if self.touches_data_db(path) {
            return Err(refused(path));
        }
        Ok(())
    }
}

fn refused(path: &Path) -> (StatusCode, String) {
    (
        StatusCode::FORBIDDEN,
        format!(
            "{PROTECTED_DATA_DB_CODE}: '{}' is CC-Panes' own database (data.db, -wal, -shm or \
             -journal in the data directory); file routes never open, write, move or delete it",
            path.display()
        ),
    )
}

/// 不跟末级符号链接：文件名（不分大小写）是 data.db 系列、且所在目录就是数据目录；
/// 或者（文件存在时）与某个 data.db 系列文件是同一个 inode（硬链接）。
fn names_a_data_db_file(data_dir: &Path, path: &Path) -> bool {
    let name_matches = path.file_name().is_some_and(|name| {
        let name = name.to_string_lossy();
        DATA_DB_FILE_NAMES
            .iter()
            .any(|protected| name.eq_ignore_ascii_case(protected))
    });
    if name_matches && crate::db_open::same_identity(parent_of(path), data_dir) == Some(true) {
        return true;
    }
    may_be_hard_link(path)
        && DATA_DB_FILE_NAMES
            .iter()
            .any(|name| crate::db_open::same_identity(path, &data_dir.join(name)) == Some(true))
}

/// 只有链接数大于 1 的普通文件才可能是另一个名字的硬链接；按名字没认出来时，
/// 只对这类文件比 inode，省掉大多数路径上的四次 `stat`。
#[cfg(unix)]
fn may_be_hard_link(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.nlink() > 1)
}

#[cfg(not(unix))]
fn may_be_hard_link(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file())
}

fn parent_of(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

#[cfg(test)]
#[path = "data_db_guard_tests.rs"]
mod tests;
