use super::*;

#[test]
fn ls_remote_prefers_peeled_tag() {
    let output = "aaa\trefs/tags/v1\nbbb\trefs/tags/v1^{}\n";
    assert_eq!(parse_ls_remote(output).as_deref(), Some("bbb"));
    assert_eq!(parse_ls_remote("ccc\tHEAD\n").as_deref(), Some("ccc"));
    assert_eq!(parse_ls_remote(""), None);
}
