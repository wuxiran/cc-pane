//! 文件类路由不碰 cc-panes 自己的 data.db（docs/123「第二轮之后仍留给 S10」）。
//!
//! 文件浏览、读写文件、本地历史这类通用文件路由由用户给路径。路径若落到数据目录下的
//! `data.db`、`data.db-wal`、`data.db-shm`、`data.db-journal`（直接写、经符号链接、`..`、
//! 大小写不同的写法、硬链接），本进程就会打开再关闭这个文件——POSIX 记录锁按进程计，
//! 关掉本进程对 data.db 的**任何** fd 都会丢掉 SQLite 连接持有的锁
//! （sqlite.org/howtocorrupt.html §2.2）。所以这些路由在动文件之前先问 [`DataDbGuard`]，
//! 命中时回 `403`。
//!
//! 判定：先比文件名（不分大小写）和所在目录、手动跟符号链接；按名字没认出来时，对普通文件
//! 逐个与 data.db 系列文件比文件身份（[`crate::db_open::same_identity`]），认出硬链接。
//! **不用大小、修改时间这类会变的元数据筛**（Codex R2 HIGH）：两次 `stat` 之间 WAL 一追加，
//! 大小就变了，真正的硬链接会被漏掉。
//!
//! - **Unix**：身份是 `stat` 得到的 (dev, inode)，全程只 `lstat` / `stat` / `readlink`，
//!   **绝不打开文件**；每个文件四次 `stat`，不再另设筛子。
//! - **Windows**：stable Rust 拿不到不开句柄的文件身份（`file_index` / `volume_serial_number` /
//!   `number_of_links` 都是 nightly），所以对每个普通文件都用 `same-file` 比
//!   （卷序列号 + 文件索引），**会打开句柄**。Windows 的 SQLite 锁（`LockFileEx`）按句柄计，
//!   关掉别的句柄不会丢锁；代价是内容搜索时每个文件多开几次句柄，正确性优先。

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
/// 或者是普通文件、且与某个 data.db 系列文件是同一个文件（硬链接）。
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
    // 「是不是普通文件」不随写入变化；大小、修改时间会变，不能拿来跳过身份比较。
    if !std::fs::metadata(path).is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    DATA_DB_FILE_NAMES
        .iter()
        .any(|name| crate::db_open::same_identity(path, &data_dir.join(name)) == Some(true))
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
