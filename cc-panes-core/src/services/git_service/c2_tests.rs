use super::GitService;

#[test]
fn malformed_fixed_width_log_record_is_rejected_as_a_whole() {
    let malformed = b"hash\0short\0author\0";
    assert!(GitService::parse_log_output(malformed).is_err());
}
