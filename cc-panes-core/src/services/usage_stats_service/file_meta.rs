//! 文件大小、修改时间与身份。

use std::fs;
use std::path::Path;

/// 不存在时为 0。
pub(super) fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |metadata| metadata.len())
}

pub(super) fn modified_mtime_ms(metadata: &fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

pub(super) fn file_identity(metadata: &fs::Metadata) -> (u64, u64) {
    // The resume id is the primary identity. These stable metadata fields detect
    // the common append/truncate/replace cases without platform-specific APIs.
    (metadata.len(), modified_mtime_ms(metadata).max(0) as u64)
}
