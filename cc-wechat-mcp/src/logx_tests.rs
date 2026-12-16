use super::*;

#[test]
fn mask_keeps_only_four_each_side() {
    let k = "0123456789abcdef0123456789abcdef";
    assert_eq!(mask_key(k), "0123…cdef");
}

#[test]
fn mask_short_is_elided() {
    assert_eq!(mask_key("abcd"), "…");
}
