use super::*;
use std::collections::HashMap;

#[test]
fn txt_is_length_prefixed_and_sorted() {
    let txt = HashMap::from([
        ("port".to_string(), "14200".to_string()),
        ("name".to_string(), "Mac".to_string()),
        ("big".to_string(), "x".repeat(300)),
    ]);
    let mut expected = vec![8u8];
    expected.extend_from_slice(b"name=Mac");
    expected.push(10);
    expected.extend_from_slice(b"port=14200");
    assert_eq!(encode_txt(&txt), expected);
}

#[test]
fn instance_name_truncates_on_char_boundary() {
    assert_eq!(instance_name("Mac-abc123"), "Mac-abc123");
    let long = "吴".repeat(30); // 90 字节
    let cut = instance_name(&long);
    assert!(cut.len() <= 63);
    assert_eq!(cut, "吴".repeat(21));
}
