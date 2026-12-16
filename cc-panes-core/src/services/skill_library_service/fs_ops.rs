//! 资源库技能的文件操作：treeHash、文件列表、带过滤的复制、目录大小。

use crate::services::user_skill_service::USER_SKILL_METADATA_FILE;
use sha2::{Digest, Sha256};
use std::io;
use std::path::{Path, PathBuf};

/// 不进 treeHash、不随技能复制的目录。
const IGNORED_DIRS: [&str; 4] = ["node_modules", ".venv", "__pycache__", ".git"];
/// 不进 treeHash 的文件（任意层级）。锁文件随安装器变化，不算用户改动。
const IGNORED_FILES: [&str; 6] = [
    ".DS_Store",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lockb",
    "uv.lock",
];
/// 符号链接环路兜底。
const MAX_DEPTH: usize = 24;

pub(crate) fn is_ignored_dir_name(name: &str) -> bool {
    IGNORED_DIRS.contains(&name)
}

/// `relative` 用 `/` 分隔。根目录的 `skill.json` 是 CC-Panes 自己的元数据，也忽略。
pub(crate) fn is_hash_ignored(relative: &str) -> bool {
    if relative == USER_SKILL_METADATA_FILE {
        return true;
    }
    let mut segments = relative.split('/').peekable();
    while let Some(segment) = segments.next() {
        let is_last = segments.peek().is_none();
        if is_last {
            return IGNORED_FILES.contains(&segment);
        }
        if is_ignored_dir_name(segment) {
            return true;
        }
    }
    false
}

/// 目录内参与 treeHash 的文件（相对路径，`/` 分隔，已排序）。
pub(crate) fn list_files(dir: &Path) -> io::Result<Vec<String>> {
    let mut files = Vec::new();
    walk(dir, "", 0, &mut files)?;
    files.sort();
    Ok(files)
}

fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<String>) -> io::Result<()> {
    if depth > MAX_DEPTH {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        let relative = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{}/{}", prefix, name)
        };
        // metadata() 跟随符号链接：导入自 ~/.agents/skills 的技能常是软链接。
        let Ok(metadata) = std::fs::metadata(entry.path()) else {
            continue;
        };
        if metadata.is_dir() {
            if is_ignored_dir_name(&name) {
                continue;
            }
            walk(&entry.path(), &relative, depth + 1, out)?;
        } else if metadata.is_file() && !is_hash_ignored(&relative) {
            out.push(relative);
        }
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{:02x}", byte)).collect()
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// `sha256(路径 + \0 + 文件sha256 + \n …)`，文件按相对路径排序。
pub(crate) fn tree_hash(dir: &Path) -> io::Result<String> {
    let mut hasher = Sha256::new();
    for relative in list_files(dir)? {
        let bytes = std::fs::read(dir.join(relative_to_native(&relative)))?;
        hasher.update(relative.as_bytes());
        hasher.update([0u8]);
        hasher.update(sha256_hex(&bytes).as_bytes());
        hasher.update(b"\n");
    }
    Ok(hex(&hasher.finalize()))
}

pub(crate) fn relative_to_native(relative: &str) -> PathBuf {
    relative.split('/').collect()
}

/// 参与哈希的文件总大小与个数。
pub(crate) fn dir_size(dir: &Path) -> io::Result<(u64, usize)> {
    let files = list_files(dir)?;
    let mut total = 0u64;
    for relative in &files {
        if let Ok(metadata) = std::fs::metadata(dir.join(relative_to_native(relative))) {
            total += metadata.len();
        }
    }
    Ok((total, files.len()))
}

/// 复制技能目录，跳过 `.git`、`node_modules` 等，符号链接按内容复制。
pub(crate) fn copy_dir_filtered(src: &Path, dst: &Path) -> io::Result<()> {
    copy_inner(src, dst, 0)
}

fn copy_inner(src: &Path, dst: &Path, depth: usize) -> io::Result<()> {
    if depth > MAX_DEPTH {
        return Ok(());
    }
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let Ok(metadata) = std::fs::metadata(entry.path()) else {
            continue;
        };
        if metadata.is_dir() {
            if is_ignored_dir_name(&name_str) {
                continue;
            }
            copy_inner(&entry.path(), &dst.join(&name), depth + 1)?;
        } else if metadata.is_file() {
            if name_str == ".DS_Store" {
                continue;
            }
            std::fs::copy(entry.path(), dst.join(&name))?;
        }
    }
    Ok(())
}

/// 先尝试 rename，跨设备失败时退回复制 + 删除。
pub(crate) fn move_dir(src: &Path, dst: &Path) -> io::Result<()> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_dir_filtered(src, dst)?;
            std::fs::remove_dir_all(src)
        }
    }
}

#[cfg(test)]
#[path = "fs_ops_tests.rs"]
mod tests;
