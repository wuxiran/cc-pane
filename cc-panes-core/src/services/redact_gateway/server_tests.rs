use super::*;
use std::io::Write;

#[test]
fn route_split_and_target_join_keep_path_and_query() {
    assert_eq!(split_route("/tok/v1/messages"), ("tok", "/v1/messages"));
    assert_eq!(split_route("/tok"), ("tok", ""));
    assert_eq!(
        target_url("https://relay.test/api", "/v1/messages", Some("beta=true")),
        "https://relay.test/api/v1/messages?beta=true"
    );
}

#[test]
fn gzip_and_identity_decode_but_unknown_encodings_are_refused() {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(b"{\"a\":1}").unwrap();
    let gz = encoder.finish().unwrap();
    assert_eq!(
        decode_body(&gz, &["gzip".to_string()]).unwrap().as_ref(),
        b"{\"a\":1}"
    );
    assert!(matches!(
        decode_body(b"x", &["identity".to_string()]).unwrap(),
        Cow::Borrowed(b"x")
    ));
    assert!(matches!(decode_body(b"x", &[]).unwrap(), Cow::Borrowed(_)));
    assert!(decode_body(b"x", &["compress".to_string()]).is_err());
    assert!(decode_body(b"not zstd", &["zstd".to_string()]).is_err());
}

/// 手工拼一个 zstd 帧（单段、Raw 块）：ruzstd 只有解码器，测试不引编码器。
pub(in crate::services::redact_gateway) fn zstd_raw_frame(content: &[u8]) -> Vec<u8> {
    assert!(content.len() < 256);
    let mut frame = vec![0x28, 0xB5, 0x2F, 0xFD, 0x20, content.len() as u8];
    let header = 1_u32 | ((content.len() as u32) << 3);
    frame.extend_from_slice(&header.to_le_bytes()[..3]);
    frame.extend_from_slice(content);
    frame
}

#[test]
fn zstd_request_bodies_decode() {
    let frame = zstd_raw_frame(b"{\"a\":1}");
    assert_eq!(
        decode_body(&frame, &["zstd".to_string()]).unwrap().as_ref(),
        b"{\"a\":1}"
    );
}

#[test]
fn model_endpoints_and_json_requests_must_be_inspected() {
    let empty = HeaderMap::new();
    assert!(must_inspect("/v1/messages", &empty));
    assert!(must_inspect("/v1/messages/count_tokens", &empty));
    assert!(must_inspect("/responses", &empty));
    assert!(must_inspect("/v1/chat/completions", &empty));
    assert!(!must_inspect("/v1/files", &empty));
    let mut json = HeaderMap::new();
    json.insert(
        header::CONTENT_TYPE,
        "application/json; charset=utf-8".parse().unwrap(),
    );
    assert!(must_inspect("/v1/files", &json));
}
