use super::decode_text_lossy_gbk;

#[test]
fn decodes_utf8_and_gbk() {
    assert_eq!(decode_text_lossy_gbk("中文".as_bytes()), "中文");
    let (gbk, _, _) = encoding_rs::GBK.encode("中文");
    assert_eq!(decode_text_lossy_gbk(&gbk), "中文");
}
