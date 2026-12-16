use super::*;
#[test]
fn accepts_only_bounded_raster_data_not_svg_or_external_requests() {
    let png = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\n")
    );
    assert!(bounded_raster(&png).is_some());
    assert!(bounded_raster("https://example.com/favicon.ico").is_none());
    assert!(bounded_raster("data:image/svg+xml;base64,PHN2Zz4=").is_none());
    assert!(bounded_raster("data:image/png;base64,PHN2Zz4=").is_none());
    assert!(bounded_raster(&format!("data:image/png;base64,{}", "A".repeat(131072))).is_none());
}
