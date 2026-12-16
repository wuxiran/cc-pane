//! 链接原件解析

use std::path::{Path, PathBuf};

/// 路径是链接（软链接 / 目录联接）时返回它指向的原件，否则原样返回。
///
/// 登录账号目录里的共享文件是指向 CLI 默认目录的链接；用「临时文件 + rename」改写这类
/// 文件前先解析到原件，免得把链接换成一份私有副本。
pub fn resolve_link_target(path: &Path) -> PathBuf {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
        }
        _ => path.to_path_buf(),
    }
}
