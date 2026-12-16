use super::*;

#[test]
fn env_file_quotes_values_for_posix_sourcing() {
    let content = super::env_file_content(&[
        ("PLAIN".to_string(), "value".to_string()),
        ("TRICKY".to_string(), "a'b $HOME `x`".to_string()),
    ]);
    assert_eq!(
        content,
        "export PLAIN='value'\nexport TRICKY='a'\\''b $HOME `x`'\n"
    );
}

#[test]
fn detects_libssh2_would_block() {
    let error = ssh2::Error::from_errno(ErrorCode::Session(LIBSSH2_ERROR_EAGAIN));
    assert!(is_would_block(&error));
}
