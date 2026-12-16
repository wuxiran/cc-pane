use super::*;

#[test]
fn decodes_the_supplied_png_pixels() {
    let image = RgbaImage::from_pixel(4, 3, image::Rgba([30, 80, 120, 255]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let decoded = decode_attachment(&STANDARD.encode(bytes.into_inner())).unwrap();
    assert_eq!(decoded, image);
}

#[test]
fn rejects_invalid_payload_without_publishing_a_file() {
    for value in ["not base64!".to_string(), STANDARD.encode(b"not an image")] {
        assert!(decode_attachment(&value).is_err());
    }
}

#[test]
fn rejects_oversized_payload_before_base64_decoding() {
    let encoded = "A".repeat(MAX_BYTES.div_ceil(3) * 4 + 1);
    let error = decode_attachment(&encoded).unwrap_err();
    assert!(error.to_string().contains("10 MiB"));
}

#[test]
fn rejects_large_dimensions_before_decoding_pixels() {
    let mut bytes = vec![0u8; 54];
    bytes[0..2].copy_from_slice(b"BM");
    bytes[10..14].copy_from_slice(&54u32.to_le_bytes());
    bytes[14..18].copy_from_slice(&40u32.to_le_bytes());
    bytes[18..22].copy_from_slice(&5000i32.to_le_bytes());
    bytes[22..26].copy_from_slice(&5000i32.to_le_bytes());
    bytes[26..28].copy_from_slice(&1u16.to_le_bytes());
    bytes[28..30].copy_from_slice(&24u16.to_le_bytes());
    let error = decode_attachment(&STANDARD.encode(bytes)).unwrap_err();
    assert!(error.to_string().contains("16 megapixel"));
}
