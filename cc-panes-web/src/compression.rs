//! REST 响应压缩：终端快照动辄几 MB，多半是空格和重复的转义序列，gzip 后只剩十几分之一。
use axum::http::{header, HeaderMap, StatusCode};
use tower_http::compression::{
    predicate::{And, Predicate, SizeAbove},
    CompressionLayer,
};
use tower_http::CompressionLevel;

/// 小响应压了也省不下什么。
const MIN_BYTES: u16 = 1024;

/// 只压文本。SSE 要逐条送达；能续传的下载要保留原始长度与字节位置（进度、Range 都靠它）；
/// WebSocket 握手没有 content-type，天然不沾。
#[derive(Clone, Copy, Debug)]
pub struct TextOnly;

impl Predicate for TextOnly {
    fn should_compress<B>(&self, response: &axum::http::Response<B>) -> bool
    where
        B: axum::body::HttpBody,
    {
        compressible(response.status(), response.headers())
    }
}

fn compressible(status: StatusCode, headers: &HeaderMap) -> bool {
    if status == StatusCode::PARTIAL_CONTENT || headers.contains_key(header::ACCEPT_RANGES) {
        return false;
    }
    let kind = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default();
    kind != "text/event-stream" && (kind == "application/json" || kind.starts_with("text/"))
}

/// 手机和浏览器都在等：用最快的一档，体积只比默认档大一点。
pub fn layer() -> CompressionLayer<And<SizeAbove, TextOnly>> {
    CompressionLayer::new()
        .quality(CompressionLevel::Fastest)
        .compress_when(SizeAbove::new(MIN_BYTES).and(TextOnly))
}

#[cfg(test)]
#[path = "compression_tests.rs"]
mod tests;
