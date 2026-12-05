//! 插件持久数据（apiVersion 2）：`<data_root>/<id>/<key>.json` 一份 JSON 文档一个文件，
//! 导入的媒体放 `<data_root>/<id>/media/`。调用方（Tauri 命令）先用
//! [`PluginService::require_permission`] 核对权限，这里只管键名、大小和落盘。

use super::{validate_id, PluginService};
use crate::utils::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// 单个数据文档的上限（序列化后的字节数）。
pub const MAX_PLUGIN_DOC_BYTES: usize = 16 * 1024 * 1024;
/// 单个导入媒体文件的上限。
pub const MAX_PLUGIN_MEDIA_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const DOC_EXT: &str = "json";
const MEDIA_DIR: &str = "media";
const MAX_KEY_LEN: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMediaFile {
    /// `media/` 里的文件名，之后用它取地址 / 删除。
    pub name: String,
    /// 绝对路径（前端转成 asset URL，asset 协议支持 Range，视频能拖进度）。
    pub path: String,
}

/// 键：字母或数字开头，只含字母、数字、`.`、`_`、`-`，最长 128。不允许 `/`，天然没有路径穿越。
pub(crate) fn validate_key(key: &str) -> AppResult<()> {
    let ok = !key.is_empty()
        && key.len() <= MAX_KEY_LEN
        && key.as_bytes()[0].is_ascii_alphanumeric()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !key.contains("..");
    if ok {
        Ok(())
    } else {
        Err(AppError::from(format!(
            "数据键「{key}」不合法：字母或数字开头，只能用字母、数字、. _ -，最长 {MAX_KEY_LEN}"
        )))
    }
}

/// 媒体文件名：同键名规则，另外不能和数据文档混淆（必须带扩展名）。
fn validate_media_name(name: &str) -> AppResult<()> {
    validate_key(name)?;
    if !name.contains('.') {
        return Err(AppError::from(format!("媒体文件名「{name}」缺少扩展名")));
    }
    Ok(())
}

/// 把任意文件名收成合法的媒体名：非法字符换成 `-`，保留扩展名；主名为空时随机起名。
fn sanitize_media_name(raw: &str) -> String {
    let path = Path::new(raw);
    let ext: String = path
        .extension()
        .map(|e| e.to_string_lossy())
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(16)
        .collect();
    let ext = if ext.is_empty() {
        "bin".to_string()
    } else {
        ext.to_ascii_lowercase()
    };
    let stem_raw = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let mapped: String = stem_raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let mut stem = mapped
        .trim_matches(|c: char| !c.is_ascii_alphanumeric())
        .to_string();
    stem.truncate(80);
    if stem.is_empty() {
        stem = format!("media-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    }
    format!("{stem}.{ext}")
}

fn write_atomic(path: &Path, bytes: &[u8]) -> AppResult<()> {
    let dir = path
        .parent()
        .ok_or_else(|| AppError::from("bad data path"))?;
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".tmp-{}", uuid::Uuid::new_v4().simple()));
    fs::write(&tmp, bytes)?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

impl PluginService {
    fn plugin_data_dir(&self, id: &str) -> AppResult<PathBuf> {
        validate_id(id)?;
        Ok(self.data_root.join(id))
    }

    fn doc_path(&self, id: &str, key: &str) -> AppResult<PathBuf> {
        validate_key(key)?;
        Ok(self.plugin_data_dir(id)?.join(format!("{key}.{DOC_EXT}")))
    }

    /// 读一份文档；不存在时 `None`。文件损坏时报错（不静默当成空，免得插件覆盖掉用户数据）。
    pub fn data_get(&self, id: &str, key: &str) -> AppResult<Option<serde_json::Value>> {
        let path = self.doc_path(id, key)?;
        let _guard = self.data_lock.lock();
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|err| AppError::from(format!("数据「{key}」已损坏：{err}"))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    pub fn data_set(&self, id: &str, key: &str, value: &serde_json::Value) -> AppResult<()> {
        let path = self.doc_path(id, key)?;
        let bytes = serde_json::to_vec(value).map_err(|e| AppError::from(e.to_string()))?;
        if bytes.len() > MAX_PLUGIN_DOC_BYTES {
            return Err(AppError::from(format!(
                "数据「{key}」太大：{} 字节，上限 {} MB",
                bytes.len(),
                MAX_PLUGIN_DOC_BYTES / 1024 / 1024
            )));
        }
        let _guard = self.data_lock.lock();
        write_atomic(&path, &bytes)
    }

    /// 删除一份文档；不存在也算成功。返回之前是否存在。
    pub fn data_delete(&self, id: &str, key: &str) -> AppResult<bool> {
        let path = self.doc_path(id, key)?;
        let _guard = self.data_lock.lock();
        match fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    /// 列出键（按字典序），可按前缀过滤。
    pub fn data_list(&self, id: &str, prefix: Option<&str>) -> AppResult<Vec<String>> {
        let dir = self.plugin_data_dir(id)?;
        let _guard = self.data_lock.lock();
        let Ok(entries) = fs::read_dir(&dir) else {
            return Ok(Vec::new());
        };
        let mut keys: Vec<String> = entries
            .flatten()
            .filter(|entry| entry.file_type().map(|t| t.is_file()).unwrap_or(false))
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().to_string();
                let key = name.strip_suffix(&format!(".{DOC_EXT}"))?.to_string();
                validate_key(&key).ok()?;
                Some(key)
            })
            .filter(|key| prefix.is_none_or(|p| key.starts_with(p)))
            .collect();
        keys.sort();
        Ok(keys)
    }

    /// 媒体目录（按需创建）。
    pub fn media_dir(&self, id: &str) -> AppResult<PathBuf> {
        let dir = self.plugin_data_dir(id)?.join(MEDIA_DIR);
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// 把本地文件复制进 `media/`，重名时加 `-1`、`-2`… 后缀。
    pub fn media_import(&self, id: &str, source: &Path) -> AppResult<PluginMediaFile> {
        let meta = fs::metadata(source)
            .map_err(|_| AppError::from(format!("找不到文件 {}", source.display())))?;
        if !meta.is_file() {
            return Err(AppError::from(format!("{} 不是文件", source.display())));
        }
        if meta.len() > MAX_PLUGIN_MEDIA_BYTES {
            return Err(AppError::from(format!(
                "文件太大：上限 {} GB",
                MAX_PLUGIN_MEDIA_BYTES / 1024 / 1024 / 1024
            )));
        }
        let raw = source
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let base = sanitize_media_name(&raw);
        let dir = self.media_dir(id)?;
        let _guard = self.data_lock.lock();
        let (stem, ext) = match base.rsplit_once('.') {
            Some((stem, ext)) => (stem.to_string(), format!(".{ext}")),
            None => (base.clone(), String::new()),
        };
        let mut name = base.clone();
        let mut n = 1;
        while dir.join(&name).exists() {
            name = format!("{stem}-{n}{ext}");
            n += 1;
        }
        validate_media_name(&name)?;
        let tmp = dir.join(format!(".tmp-{}", uuid::Uuid::new_v4().simple()));
        let copied = fs::copy(source, &tmp).and_then(|_| fs::rename(&tmp, dir.join(&name)));
        if let Err(err) = copied {
            let _ = fs::remove_file(&tmp);
            return Err(err.into());
        }
        Ok(PluginMediaFile {
            path: dir.join(&name).to_string_lossy().to_string(),
            name,
        })
    }

    /// 媒体文件的绝对路径（必须存在）。
    pub fn media_path(&self, id: &str, name: &str) -> AppResult<PathBuf> {
        validate_media_name(name)?;
        let path = self.plugin_data_dir(id)?.join(MEDIA_DIR).join(name);
        if !path.is_file() {
            return Err(AppError::from(format!("媒体文件 {name} 不存在")));
        }
        Ok(path)
    }

    pub fn media_remove(&self, id: &str, name: &str) -> AppResult<bool> {
        validate_media_name(name)?;
        let path = self.plugin_data_dir(id)?.join(MEDIA_DIR).join(name);
        let _guard = self.data_lock.lock();
        match fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    /// `media/` 里的文件名列表。
    pub fn media_list(&self, id: &str) -> AppResult<Vec<String>> {
        let dir = self.plugin_data_dir(id)?.join(MEDIA_DIR);
        let Ok(entries) = fs::read_dir(&dir) else {
            return Ok(Vec::new());
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| validate_media_name(n).is_ok())
            .collect();
        names.sort();
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_reject_traversal_and_odd_characters() {
        for ok in ["projects", "drama.v1", "a_b-c", "legacy-import", "9"] {
            assert!(validate_key(ok).is_ok(), "{ok}");
        }
        for bad in [
            "", "../x", "a/b", "a\\b", ".hidden", "-x", "a..b", "中文", "a b", "a:b",
        ] {
            assert!(validate_key(bad).is_err(), "{bad}");
        }
        assert!(validate_key(&"k".repeat(MAX_KEY_LEN + 1)).is_err());
    }

    #[test]
    fn media_names_are_sanitized() {
        assert_eq!(sanitize_media_name("my clip.mp4"), "my-clip.mp4");
        assert_eq!(sanitize_media_name("passwd..txt"), "passwd.txt");
        assert!(sanitize_media_name("视频.MP4").starts_with("media-"));
        assert!(sanitize_media_name("视频.MP4").ends_with(".mp4"));
        assert!(validate_media_name(&sanitize_media_name("视频.mp4")).is_ok());
        assert!(sanitize_media_name("noext").ends_with(".bin"));
    }
}
