//! 手机 / 浏览器上传图片附件：存进桌面粘贴图片同一个目录（`<data_dir>/screenshots/`），返回绝对路径。
//! 客户端再把路径按粘贴写进终端（与桌面在终端里粘贴图片同一个效果，Claude / Codex 认路径为图片）。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use axum::{http::StatusCode, Json};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};

/// 单张图片上限（解码后）。手机端会先压缩，正常只有几百 KB。
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
/// 请求体上限：base64 膨胀 4/3，再留点 JSON 余量。
pub const BODY_LIMIT: usize = MAX_IMAGE_BYTES / 3 * 4 + 64 * 1024;

/// 任意文件附件上限（解码后）。
pub const MAX_FILE_BYTES: usize = 25 * 1024 * 1024;
/// 文件上传请求体上限。
pub const FILE_BODY_LIMIT: usize = MAX_FILE_BYTES / 3 * 4 + 64 * 1024;

static ATTACHMENTS_DIR: OnceLock<PathBuf> = OnceLock::new();
static UPLOADS_DIR: OnceLock<PathBuf> = OnceLock::new();

/// 启动时设定保存目录（图片 `<data_dir>/screenshots`，其他文件 `<data_dir>/uploads`）。
pub fn init_dir(data_dir: &Path) {
    let _ = ATTACHMENTS_DIR.set(data_dir.join("screenshots"));
    let _ = UPLOADS_DIR.set(data_dir.join("uploads"));
}

/// 上传文件目录（`<data_dir>/uploads`）；未初始化返回 None。文件传输（docs/119）也存这里。
pub fn uploads_dir() -> Option<PathBuf> {
    UPLOADS_DIR.get().cloned()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadFileRequest {
    pub data_base64: String,
    pub file_name: String,
}

/// 手机上传任意文件（文档、日志、压缩包……）：存进 `<data_dir>/uploads/`，返回绝对路径供粘进终端。
pub async fn upload_file(
    Json(req): Json<UploadFileRequest>,
) -> Result<Json<UploadImageResponse>, (StatusCode, String)> {
    let dir = UPLOADS_DIR.get().cloned().ok_or((
        StatusCode::SERVICE_UNAVAILABLE,
        "Upload directory is not configured".to_string(),
    ))?;
    let path =
        tokio::task::spawn_blocking(move || save_file(&dir, &req.data_base64, &req.file_name))
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(Json(UploadImageResponse {
        path: path.to_string_lossy().to_string(),
    }))
}

fn save_file(dir: &Path, encoded: &str, file_name: &str) -> Result<PathBuf, (StatusCode, String)> {
    if encoded.len() > MAX_FILE_BYTES.div_ceil(3) * 4 + 4 {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "File exceeds 25 MiB".into()));
    }
    let bytes = STANDARD
        .decode(encoded.trim())
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid base64 file".to_string()))?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "File exceeds 25 MiB".into()));
    }
    std::fs::create_dir_all(dir).map_err(internal)?;
    let name = format!(
        "{}_{}_{}",
        chrono::Local::now().format("%Y%m%d_%H%M%S"),
        &random_suffix()[..6],
        safe_file_name(file_name)
    );
    let path = dir.join(name);
    std::fs::write(&path, &bytes).map_err(internal)?;
    Ok(path)
}

/// 只留文件名本身（去掉目录部分），把空白、引号、shell 特殊字符换成 `_`，
/// 这样路径直接粘进终端不用加引号；中文等非 ASCII 字母保留。空名 / 只剩点时用 `file`。
pub(crate) fn safe_file_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let mut out: String = base
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    while out.starts_with('.') {
        out.remove(0);
    }
    if out.chars().count() > 120 {
        let keep: String = out
            .chars()
            .rev()
            .take(120)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        out = keep;
    }
    if out.is_empty() {
        "file".to_string()
    } else {
        out
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadImageRequest {
    pub data_base64: String,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct UploadImageResponse {
    pub path: String,
}

pub async fn upload_image(
    Json(req): Json<UploadImageRequest>,
) -> Result<Json<UploadImageResponse>, (StatusCode, String)> {
    let dir = ATTACHMENTS_DIR.get().cloned().ok_or((
        StatusCode::SERVICE_UNAVAILABLE,
        "Attachment directory is not configured".to_string(),
    ))?;
    let path = tokio::task::spawn_blocking(move || save_image(&dir, &req.data_base64))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(Json(UploadImageResponse {
        path: path.to_string_lossy().to_string(),
    }))
}

/// 解码、按文件头确认是图片、写入。文件名与桌面截图同一格式，桌面的过期清理会一并处理。
fn save_image(dir: &Path, encoded: &str) -> Result<PathBuf, (StatusCode, String)> {
    let bad = |msg: &str| (StatusCode::BAD_REQUEST, msg.to_string());
    if encoded.len() > MAX_IMAGE_BYTES.div_ceil(3) * 4 + 4 {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "Image exceeds 10 MiB".into()));
    }
    let bytes = STANDARD
        .decode(encoded.trim())
        .map_err(|_| bad("Invalid base64 image"))?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "Image exceeds 10 MiB".into()));
    }
    let ext = image_extension(&bytes).ok_or_else(|| bad("Unsupported image format"))?;
    std::fs::create_dir_all(dir).map_err(internal)?;
    let name = format!(
        "screenshot_{}_{}.{}",
        chrono::Local::now().format("%Y%m%d_%H%M%S_%3f"),
        random_suffix(),
        ext
    );
    let path = dir.join(name);
    std::fs::write(&path, &bytes).map_err(internal)?;
    Ok(path)
}

fn internal(e: std::io::Error) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

pub(crate) fn random_suffix() -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    (0..16)
        .map(|_| format!("{:x}", rng.gen_range(0..16u8)))
        .collect()
}

/// 按文件头识别常见图片格式。
fn image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ccpanes-attach-{name}-{}", random_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn saves_png_and_jpeg_with_matching_extension() {
        let dir = temp_dir("ok");
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0];
        let path = save_image(&dir, &STANDARD.encode(png)).unwrap();
        assert!(path.starts_with(&dir));
        assert_eq!(path.extension().unwrap(), "png");
        assert!(path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("screenshot_"));
        assert_eq!(std::fs::read(&path).unwrap(), png);
        let jpg = save_image(&dir, &STANDARD.encode([0xFF, 0xD8, 0xFF, 0xE0])).unwrap();
        assert_eq!(jpg.extension().unwrap(), "jpg");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_non_images_and_bad_base64_without_writing() {
        let dir = temp_dir("bad");
        assert_eq!(
            save_image(&dir, "not base64!").unwrap_err().0,
            StatusCode::BAD_REQUEST
        );
        let err = save_image(&dir, &STANDARD.encode(b"#!/bin/sh\nrm -rf /")).unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_oversized_payload() {
        let dir = temp_dir("big");
        let huge = "A".repeat(BODY_LIMIT);
        assert_eq!(
            save_image(&dir, &huge).unwrap_err().0,
            StatusCode::PAYLOAD_TOO_LARGE
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saves_any_file_under_a_shell_safe_name() {
        let dir = temp_dir("file");
        let path = save_file(
            &dir,
            &STANDARD.encode(b"hello"),
            "../../etc/my report (v2).pdf",
        )
        .unwrap();
        assert!(path.starts_with(&dir));
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.ends_with("_my_report__v2_.pdf"), "{name}");
        assert!(!name.contains(' ') && !name.contains('/'));
        assert_eq!(std::fs::read(&path).unwrap(), b"hello");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn file_names_keep_unicode_and_fall_back_when_empty() {
        assert_eq!(safe_file_name("需求说明.docx"), "需求说明.docx");
        assert_eq!(safe_file_name("..."), "file");
        assert_eq!(safe_file_name(".env"), "env");
        assert_eq!(safe_file_name("a'b\"c;d.txt"), "a_b_c_d.txt");
    }
}
