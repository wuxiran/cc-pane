use super::*;
use axum::body::Bytes;
use cc_panes_core::models::transfer::TransferSender;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ccp-transfers-{name}-{}", new_transfer_id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn record(
    id: &str,
    direction: TransferDirection,
    target: Option<&str>,
    created_at: i64,
) -> TransferRecord {
    TransferRecord {
        id: id.into(),
        direction,
        file_name: "a.txt".into(),
        size: 1,
        mime_type: "text/plain".into(),
        path: "/tmp/a.txt".into(),
        note: None,
        sender: TransferSender::Desktop,
        sender_label: None,
        target_device_id: target.map(str::to_string),
        source_device_id: None,
        session_id: None,
        created_at,
        expires_at: created_at + TRANSFER_TTL_MS,
        source_mtime: None,
        delivered_to: vec![],
        pushed_at: None,
    }
}

#[test]
fn range_parsing_covers_single_suffix_open_and_invalid_forms() {
    use RangeOutcome::*;
    assert_eq!(parse_range(None, 100), Full);
    assert_eq!(
        parse_range(Some("bytes=0-9"), 100),
        Partial { start: 0, end: 9 }
    );
    assert_eq!(
        parse_range(Some("bytes=90-"), 100),
        Partial { start: 90, end: 99 }
    );
    assert_eq!(
        parse_range(Some("bytes=90-500"), 100),
        Partial { start: 90, end: 99 },
        "end clamps"
    );
    assert_eq!(
        parse_range(Some("bytes=-10"), 100),
        Partial { start: 90, end: 99 }
    );
    assert_eq!(
        parse_range(Some("bytes=-500"), 100),
        Partial { start: 0, end: 99 }
    );
    assert_eq!(
        parse_range(Some(" bytes= 5 - 6 "), 100),
        Partial { start: 5, end: 6 }
    );
    // 不满足
    assert_eq!(parse_range(Some("bytes=100-"), 100), Unsatisfiable);
    assert_eq!(parse_range(Some("bytes=200-300"), 100), Unsatisfiable);
    assert_eq!(parse_range(Some("bytes=-0"), 100), Unsatisfiable);
    assert_eq!(parse_range(Some("bytes=0-"), 0), Unsatisfiable);
    assert_eq!(parse_range(Some("bytes=-5"), 0), Unsatisfiable);
    // 语法不认识 / 多段 → 忽略，回整文件
    assert_eq!(parse_range(Some("items=0-1"), 100), Full);
    assert_eq!(parse_range(Some("bytes=0-1,5-6"), 100), Full);
    assert_eq!(parse_range(Some("bytes=9-3"), 100), Full);
    assert_eq!(parse_range(Some("bytes=a-3"), 100), Full);
    assert_eq!(parse_range(Some("bytes=-"), 100), Full);
    assert_eq!(parse_range(Some("bytes=5"), 100), Full);
    assert_eq!(
        parse_range(Some("bytes=99999999999999999999999-"), 100),
        Full
    );
}

#[test]
fn content_disposition_has_ascii_fallback_and_utf8_name() {
    assert_eq!(
        content_disposition("report v2.pdf"),
        "attachment; filename=\"report v2.pdf\"; filename*=UTF-8''report%20v2.pdf"
    );
    let cjk = content_disposition("需求\"说明.docx");
    assert!(cjk.starts_with("attachment; filename=\"___"), "{cjk}");
    assert!(
        cjk.contains("filename*=UTF-8''%E9%9C%80%E6%B1%82%22%E8%AF%B4%E6%98%8E.docx"),
        "{cjk}"
    );
}

#[test]
fn list_views_filter_by_device_and_since() {
    let now = 1_000_000;
    let records = vec![
        record("c", TransferDirection::ToPhone, None, now - 10),
        record("b", TransferDirection::ToPhone, Some("dev-b"), now - 20),
        record("a", TransferDirection::ToComputer, None, now - 30),
        record(
            "old",
            TransferDirection::ToPhone,
            None,
            now - TRANSFER_TTL_MS - 1,
        ),
    ];
    let ids = |views: Vec<TransferView>| views.into_iter().map(|v| v.record.id).collect::<Vec<_>>();
    assert_eq!(
        ids(list_views(records.clone(), Some("dev-a"), None, now)),
        vec!["c"]
    );
    assert_eq!(
        ids(list_views(records.clone(), Some("dev-b"), None, now)),
        vec!["c", "b"]
    );
    assert_eq!(
        ids(list_views(
            records.clone(),
            Some("dev-b"),
            Some(now - 15),
            now
        )),
        vec!["c"]
    );
    assert_eq!(
        ids(list_views(records.clone(), None, None, now)),
        vec!["c", "b", "a", "old"]
    );
}

#[test]
fn device_access_allows_visible_to_phone_and_own_uploads_only() {
    let now = 100;
    let mut upload = record("u", TransferDirection::ToComputer, None, now);
    upload.source_device_id = Some("dev-a".into());
    assert!(device_may_access(&upload, "dev-a", now));
    assert!(!device_may_access(&upload, "dev-b", now));
    let targeted = record("t", TransferDirection::ToPhone, Some("dev-b"), now);
    assert!(device_may_access(&targeted, "dev-b", now));
    assert!(!device_may_access(&targeted, "dev-a", now));
}

#[test]
fn pending_pushes_skip_pushed_old_and_uploads() {
    let now = 50 * 60 * 1000;
    let fresh = record("fresh", TransferDirection::ToPhone, None, now - 1000);
    let mut pushed = record("pushed", TransferDirection::ToPhone, None, now - 1000);
    pushed.pushed_at = Some(now);
    let stale = record(
        "stale",
        TransferDirection::ToPhone,
        None,
        now - PUSH_MAX_AGE_MS - 1,
    );
    let upload = record("up", TransferDirection::ToComputer, None, now - 1000);
    let pending = pending_pushes(&[fresh, pushed, stale, upload], now);
    assert_eq!(
        pending.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        vec!["fresh"]
    );
}

fn chunks(parts: Vec<&'static [u8]>) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Unpin {
    futures_util::stream::iter(parts.into_iter().map(|p| Ok(Bytes::from_static(p))))
}

#[tokio::test]
async fn upload_stream_writes_final_file_with_safe_name() {
    let dir = temp_dir("upload");
    let (path, size, clean) = save_upload_stream(
        &dir,
        "../my report (1).pdf",
        chunks(vec![b"hel", b"lo"]),
        100,
    )
    .await
    .unwrap();
    assert_eq!(size, 5);
    assert_eq!(clean, "my_report__1_.pdf");
    assert!(path.starts_with(&dir));
    assert!(path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .ends_with("_my_report__1_.pdf"));
    assert_eq!(std::fs::read(&path).unwrap(), b"hello");
    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".partial-"))
        .collect();
    assert!(leftovers.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn upload_over_limit_is_413_and_leaves_nothing() {
    let dir = temp_dir("upload-big");
    let err = save_upload_stream(&dir, "big.bin", chunks(vec![b"12345", b"67890", b"x"]), 10)
        .await
        .unwrap_err();
    assert_eq!(err.0, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn upload_stream_error_is_400_and_cleans_partial() {
    let dir = temp_dir("upload-err");
    let stream = futures_util::stream::iter(vec![
        Ok(Bytes::from_static(b"abc")),
        Err(std::io::Error::other("connection reset")),
    ]);
    let err = save_upload_stream(&dir, "x.txt", stream, 100)
        .await
        .unwrap_err();
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn upload_record_carries_device_identity() {
    let device = DeviceTokenRecord {
        paired: true,
        id: "dev-1".into(),
        name: "wu 的 iPhone".into(),
        hint: "ccp_dev_ab".into(),
        token_sha256: "x".into(),
        created_at: "2026-01-01T00:00:00Z".into(),
        expires_at: None,
    };
    let r = upload_record(
        Path::new("/u/f.png"),
        9,
        "f.png",
        Some(&device),
        Some(" s1 ".into()),
        10,
    );
    assert_eq!(r.direction, TransferDirection::ToComputer);
    assert_eq!(r.sender, TransferSender::Device);
    assert_eq!(r.sender_label.as_deref(), Some("wu 的 iPhone"));
    assert_eq!(r.source_device_id.as_deref(), Some("dev-1"));
    assert_eq!(r.session_id.as_deref(), Some("s1"));
    assert_eq!(r.mime_type, "image/png");
    let web = upload_record(Path::new("/u/f"), 1, "f", None, None, 10);
    assert_eq!(web.sender_label.as_deref(), Some("Web"));
    assert!(web.source_device_id.is_none());
}

async fn body_bytes(response: Response) -> Vec<u8> {
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec()
}

#[tokio::test]
async fn serve_file_full_partial_unsatisfiable_and_gone() {
    let dir = temp_dir("serve");
    let path = dir.join("data.bin");
    std::fs::write(&path, b"0123456789").unwrap();

    let full = serve_file(&path, "data.bin", "application/octet-stream", None).await;
    assert_eq!(full.status(), StatusCode::OK);
    assert_eq!(full.headers()[header::CONTENT_LENGTH], "10");
    assert_eq!(full.headers()[header::ACCEPT_RANGES], "bytes");
    assert!(full.headers()[header::CONTENT_DISPOSITION]
        .to_str()
        .unwrap()
        .contains("data.bin"));
    assert_eq!(body_bytes(full).await, b"0123456789");

    let partial = serve_file(
        &path,
        "data.bin",
        "application/octet-stream",
        Some("bytes=2-5"),
    )
    .await;
    assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(partial.headers()[header::CONTENT_RANGE], "bytes 2-5/10");
    assert_eq!(partial.headers()[header::CONTENT_LENGTH], "4");
    assert_eq!(body_bytes(partial).await, b"2345");

    let tail = serve_file(
        &path,
        "data.bin",
        "application/octet-stream",
        Some("bytes=7-"),
    )
    .await;
    assert_eq!(body_bytes(tail).await, b"789");

    let bad = serve_file(
        &path,
        "data.bin",
        "application/octet-stream",
        Some("bytes=10-"),
    )
    .await;
    assert_eq!(bad.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(bad.headers()[header::CONTENT_RANGE], "bytes */10");

    std::fs::remove_file(&path).unwrap();
    let gone = serve_file(&path, "data.bin", "application/octet-stream", None).await;
    assert_eq!(gone.status(), StatusCode::GONE);
    let dir_as_file = serve_file(&dir, "x", "application/octet-stream", None).await;
    assert_eq!(dir_as_file.status(), StatusCode::GONE);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn transfer_errors_map_to_http_status() {
    assert_eq!(
        transfer_error_response(TransferError::NotFound("/x".into())).status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        transfer_error_response(TransferError::NotAFile("/x".into())).status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        transfer_error_response(TransferError::Invalid("bad".into())).status(),
        StatusCode::BAD_REQUEST
    );
}
