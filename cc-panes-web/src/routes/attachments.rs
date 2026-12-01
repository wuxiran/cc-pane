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

static ATTACHMENTS_DIR: OnceLock<PathBuf> = OnceLock::new();

/// 启动时设定保存目录（`<data_dir>/screenshots`）。
pub fn init_dir(data_dir: &Path) {
    let _ = ATTACHMENTS_DIR.set(data_dir.join("screenshots"));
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

fn random_suffix() -> String {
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
}
