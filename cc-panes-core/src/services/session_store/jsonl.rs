//! 多家 CLI 共用的 JSONL 读取：收集文件、逐行解析、从尾部找最后一条摘要。

use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const TAIL_BLOCK_SIZE: usize = 8192;
const PREVIEW_CHARS: usize = 80;

pub(crate) fn is_jsonl(path: &Path) -> bool {
    path.extension().and_then(|value| value.to_str()) == Some("jsonl")
}

pub(crate) fn file_stem(path: &Path) -> Option<String> {
    path.file_stem()
        .map(|value| value.to_string_lossy().to_string())
}

pub(crate) fn collect_jsonl_files(root: &Path) -> Vec<PathBuf> {
    fn visit(root: &Path, files: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(root) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                visit(&path, files);
            } else if is_jsonl(&path) {
                files.push(path);
            }
        }
    }
    let mut files = Vec::new();
    visit(root, &mut files);
    files
}

/// 最多收 `limit` 个文件，且不跟随指到 `root` 之外的链接。返回规范化后的路径。
pub(crate) fn collect_jsonl_files_limited(root: &Path, limit: usize) -> Vec<PathBuf> {
    fn visit(root: &Path, allowed_root: &Path, files: &mut Vec<PathBuf>, limit: usize) {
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
                visit(&path, allowed_root, files, limit);
            } else if is_jsonl(&path) {
                files.push(path);
            }
        }
    }
    let mut files = Vec::new();
    if let Ok(root) = fs::canonicalize(root) {
        visit(&root, &root, &mut files, limit);
    }
    files
}

/// 逐行读整个文件，把能解析的 JSON 交给 `observe`。返回读过的字节数。
pub(super) fn for_each_json(path: &Path, mut observe: impl FnMut(&Value)) -> Result<u64, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let mut bytes_read = 0u64;
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        if read == 0 {
            return Ok(bytes_read);
        }
        bytes_read += read as u64;
        if let Ok(json) = serde_json::from_str::<Value>(line.trim()) {
            observe(&json);
        }
    }
}

/// 从文件尾部往前分块找最后一条能取出摘要的行。返回摘要与读过的字节数。
pub(super) fn last_summary(
    path: &Path,
    summary_of: fn(&Value) -> Option<String>,
) -> Result<(String, u64), String> {
    let summary_from_line = |raw: &[u8]| summary_of(&serde_json::from_slice::<Value>(raw).ok()?);
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let mut position = file.metadata().map_err(|error| error.to_string())?.len();
    let mut carry = Vec::new();
    let mut bytes_read = 0u64;

    while position > 0 {
        let chunk_size = position.min(TAIL_BLOCK_SIZE as u64) as usize;
        position -= chunk_size as u64;
        file.seek(SeekFrom::Start(position))
            .map_err(|error| error.to_string())?;
        let mut chunk = vec![0u8; chunk_size];
        file.read_exact(&mut chunk)
            .map_err(|error| error.to_string())?;
        bytes_read += chunk_size as u64;
        chunk.extend_from_slice(&carry);

        let mut lines = chunk.split(|byte| *byte == b'\n');
        let first = lines.next().unwrap_or_default().to_vec();
        let complete = lines.collect::<Vec<_>>();
        for raw in complete.into_iter().rev() {
            if let Some(summary) = summary_from_line(raw) {
                return Ok((truncate_text(&summary), bytes_read));
            }
        }
        carry = first;
    }

    Ok((
        summary_from_line(&carry)
            .map(|summary| truncate_text(&summary))
            .unwrap_or_default(),
        bytes_read,
    ))
}

/// 消息正文：字符串，或 `[{type:text|input_text|output_text, text}]`。
pub(super) fn content_text(content: &Value) -> Option<String> {
    if let Some(text) = content
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        return Some(text.to_string());
    }
    let texts = content
        .as_array()?
        .iter()
        .filter(|item| {
            matches!(
                item.get("type").and_then(Value::as_str),
                Some("text" | "input_text" | "output_text")
            )
        })
        .filter_map(|item| item.get("text").and_then(Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty() && !text.contains("tool_use_id"))
        .collect::<Vec<_>>();
    (!texts.is_empty()).then(|| texts.join("\n"))
}

pub(super) fn truncate_text(text: &str) -> String {
    let mut chars = text.trim().chars();
    let value = chars.by_ref().take(PREVIEW_CHARS).collect::<String>();
    if chars.next().is_some() {
        format!("{value}...")
    } else {
        value
    }
}
