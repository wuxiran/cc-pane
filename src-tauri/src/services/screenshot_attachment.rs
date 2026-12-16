use crate::utils::AppResult;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{ImageReader, RgbaImage};
use std::io::Cursor;

const MAX_BYTES: usize = 10 * 1024 * 1024;
const MAX_PIXELS: u64 = 16 * 1024 * 1024;

/// Decode the actual pasted/dropped file, never whatever is on the clipboard now.
pub(super) fn decode_attachment(encoded: &str) -> AppResult<RgbaImage> {
    if encoded.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err("Image exceeds the 10 MiB attachment limit".into());
    }
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| "Invalid image attachment encoding")?;
    if bytes.len() > MAX_BYTES {
        return Err("Image exceeds the 10 MiB attachment limit".into());
    }
    let (width, height) = ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| format!("Unable to identify image attachment: {e}"))?
        .into_dimensions()
        .map_err(|e| format!("Invalid image attachment: {e}"))?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err("Image dimensions exceed the 16 megapixel attachment limit".into());
    }
    let mut reader = ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| format!("Unable to identify image attachment: {e}"))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    reader
        .decode()
        .map(|image| image.into_rgba8())
        .map_err(|e| format!("Unable to decode image attachment: {e}").into())
}

#[cfg(test)]
#[path = "screenshot_attachment_tests.rs"]
mod tests;
