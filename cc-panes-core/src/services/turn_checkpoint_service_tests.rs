use super::*;
#[test]
fn metadata_errors_are_bounded_without_breaking_utf8() {
    let reason = bounded_reason(&AppError::from("错误".repeat(10_000)));
    assert!(reason.len() < 8 * 1024 + 32);
    assert!(reason.ends_with("[error truncated]"));
    let json = serde_json::to_vec(&reason).unwrap();
    assert_eq!(serde_json::from_slice::<String>(&json).unwrap(), reason);
}
