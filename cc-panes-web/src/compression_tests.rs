use super::*;
use axum::{body::Body, http::Request, response::IntoResponse, routing::get, Json, Router};
use tower::ServiceExt;

/// 像 TUI 回放的内容：光标定位 + 颜色 + 大片空格 + 每行不同的文字。
fn terminal_like(bytes: usize) -> String {
    let mut text = String::with_capacity(bytes + 200);
    let mut seed = 7u64;
    while text.len() < bytes {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        text.push_str(&format!(
            "\u{1b}[{};1H\u{1b}[38;2;{};120;90m  {seed:x} running cargo test{:60}\u{1b}[0m\r\n",
            seed % 50,
            seed % 255,
            ""
        ));
    }
    text
}

fn app() -> Router {
    let typed = |kind: &'static str| {
        move || async move { ([(header::CONTENT_TYPE, kind)], "x".repeat(4096)) }
    };
    Router::new()
        .route(
            "/snapshot",
            get(|| async { Json(serde_json::json!({ "delta": terminal_like(5_000_000) })) }),
        )
        .route("/small", get(|| async { Json(1) }))
        .route("/sse", get(typed("text/event-stream")))
        .route("/zip", get(typed("application/zip")))
        .route("/image", get(typed("image/png")))
        .route(
            "/download",
            get(|| async {
                let headers = [
                    (header::CONTENT_TYPE, "text/plain"),
                    (header::ACCEPT_RANGES, "bytes"),
                ];
                (headers, "x".repeat(4096)).into_response()
            }),
        )
        .route(
            "/partial",
            get(|| async {
                let headers = [(header::CONTENT_TYPE, "text/plain")];
                (StatusCode::PARTIAL_CONTENT, headers, "x".repeat(4096)).into_response()
            }),
        )
        .layer(layer())
}

async fn fetch(path: &str, gzip: bool) -> (Option<String>, usize) {
    let mut request = Request::get(path);
    if gzip {
        request = request.header(header::ACCEPT_ENCODING, "gzip, deflate, br");
    }
    let response = app()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let encoding = response
        .headers()
        .get(header::CONTENT_ENCODING)
        .map(|value| value.to_str().unwrap().to_string());
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (encoding, body.len())
}

#[tokio::test]
async fn large_snapshots_are_compressed_only_for_clients_that_accept_it() {
    let started = std::time::Instant::now();
    let (plain_encoding, plain) = fetch("/snapshot", false).await;
    let plain_time = started.elapsed();
    let started = std::time::Instant::now();
    let (encoding, packed) = fetch("/snapshot", true).await;
    println!(
        "plain {plain} B in {plain_time:?}, gzip {packed} B in {:?}",
        started.elapsed()
    );
    assert_eq!(plain_encoding, None);
    assert!(plain > 5_000_000);
    assert_eq!(encoding.as_deref(), Some("gzip"));
    assert!(packed * 4 < plain, "{packed} of {plain}");
}

#[tokio::test]
async fn streams_downloads_and_packed_files_stay_untouched() {
    for path in ["/small", "/sse", "/zip", "/image", "/download", "/partial"] {
        assert_eq!(fetch(path, true).await.0, None, "{path}");
    }
}
