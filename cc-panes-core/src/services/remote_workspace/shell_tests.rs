use super::*;

#[test]
fn capture_keeps_both_ends_and_never_splits_characters() {
    let mut capture = Capture::default();
    capture.push(&vec![b'a'; KEEP - 1]);
    capture.push("中文".as_bytes());
    assert!(capture.text().ends_with("a中文"));
    capture.push(&vec![b'b'; KEEP * 2]);
    capture.push(b"end");
    let text = capture.text();
    assert!(text.starts_with("aaa") && text.ends_with("end"));
    assert!(text.contains("bytes omitted"));
    assert!(text.len() < KEEP * 2 + 100);
}
