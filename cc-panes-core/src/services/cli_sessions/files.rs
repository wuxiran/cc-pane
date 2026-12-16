//! 会话目录里的 JSONL 文件枚举。
use std::fs;
use std::path::{Path, PathBuf};

fn is_jsonl(path: &Path) -> bool {
    path.extension().and_then(|value| value.to_str()) == Some("jsonl")
}

pub(crate) fn collect_jsonl_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_into(root, &mut files);
    files
}

fn collect_into(root: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_into(&path, files);
        } else if is_jsonl(&path) {
            files.push(path);
        }
    }
}

/// 同上，但最多 `limit` 个，且不跟着符号链接走出 `root`。返回规范化后的路径。
pub(crate) fn collect_jsonl_files_limited(root: &Path, limit: usize) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Ok(root) = fs::canonicalize(root) {
        collect_limited_into(&root, &root, &mut files, limit);
    }
    files
}

fn collect_limited_into(root: &Path, allowed_root: &Path, files: &mut Vec<PathBuf>, limit: usize) {
    if files.len() >= limit {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if files.len() >= limit {
            break;
        }
        let path = match fs::canonicalize(entry.path()) {
            Ok(path) if path.starts_with(allowed_root) => path,
            _ => continue,
        };
        if path.is_dir() {
            collect_limited_into(&path, allowed_root, files, limit);
        } else if is_jsonl(&path) {
            files.push(path);
        }
    }
}
