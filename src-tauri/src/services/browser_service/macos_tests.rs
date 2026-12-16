use super::*;

#[test]
fn snapshot_geometry_is_bounded_before_native_allocation() {
    assert!(validate_snapshot_size(3840.0, 2160.0, 2.0).is_ok());
    assert!(validate_snapshot_size(0.0, 2160.0, 2.0).is_err());
    assert!(validate_snapshot_size(f64::NAN, 2160.0, 2.0).is_err());
    assert!(validate_snapshot_size(8000.0, 8000.0, 2.0).is_err());
}

#[test]
fn blocking_png_encoder_preserves_fixture_pixels() {
    let image = image::RgbImage::from_pixel(4, 3, image::Rgb([220, 30, 40]));
    let mut tiff = std::io::Cursor::new(Vec::new());
    image.write_to(&mut tiff, image::ImageFormat::Tiff).unwrap();
    let response = png_response(tiff.get_ref()).unwrap();
    let png = super::super::decode_cdp_screenshot(&response).unwrap();
    let image = image::load_from_memory(&png).unwrap().to_rgb8();
    assert_eq!(image.dimensions(), (4, 3));
    assert_eq!(image.get_pixel(2, 1).0, [220, 30, 40]);
    assert!(png_response(b"not an image").is_err());
}

#[test]
fn unsupported_protocol_features_fail_explicitly() {
    assert!(Operation::parse("Network.enable", "{}").is_err());
    assert!(Operation::parse("Runtime.evaluate", r#"{"expression":"1"}"#).is_err());
    assert!(Operation::parse("Page.captureScreenshot", r#"{"format":"jpeg"}"#).is_err());
    assert!(Operation::parse(
        "Page.captureScreenshot",
        r#"{"captureBeyondViewport":true}"#
    )
    .is_err());
    assert!(Operation::parse("Page.captureScreenshot", r#"{"clip":{}}"#).is_err());
    assert!(Operation::parse("Page.captureScreenshot", "not-json").is_err());
}

#[test]
fn native_click_converts_css_pixels_and_rejects_out_of_bounds() {
    assert_eq!(
        click_point(20.0, 40.0, 400.0, 300.0, 1.5, false).unwrap(),
        (30.0, 240.0)
    );
    assert_eq!(
        click_point(20.0, 40.0, 400.0, 300.0, 1.5, true).unwrap(),
        (30.0, 60.0)
    );
    assert!(click_point(400.0, 0.0, 400.0, 300.0, 1.0, true).is_err());
    assert!(click_point(-1.0, 0.0, 400.0, 300.0, 1.0, true).is_err());
    assert!(click_point(0.0, f64::NAN, 400.0, 300.0, 1.0, true).is_err());
    assert!(click_point(0.0, 0.0, 400.0, 300.0, 0.0, true).is_err());
}

#[tokio::test]
async fn late_native_callback_is_safe_after_timeout_or_cancellation() {
    let (sender, receiver) = oneshot::channel();
    let reply = Arc::new(Mutex::new(Some(sender)));
    drop(receiver);
    assert!(is_closed(&reply));
    complete(&reply, Ok("late".into()));
    complete(&reply, Ok("duplicate".into()));
    assert!(is_closed(&reply));
}
