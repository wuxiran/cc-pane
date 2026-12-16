use super::*;

#[test]
fn identity_tracks_contents_even_when_path_and_file_length_match() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("daemon");
    std::fs::write(&path, b"abc").unwrap();
    let first = binary_sha256(&path).unwrap();
    assert_eq!(
        first,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    std::fs::write(&path, b"xyz").unwrap();
    assert_ne!(first, binary_sha256(&path).unwrap());
}

#[test]
fn missing_binary_is_an_error_not_a_matching_identity() {
    let dir = tempfile::tempdir().unwrap();
    assert!(binary_sha256(&dir.path().join("missing")).is_err());
}
