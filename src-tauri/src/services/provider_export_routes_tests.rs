use super::*;

#[test]
fn code_shape() {
    assert!(is_well_formed_code("012345"));
    assert!(is_well_formed_code(" 012345 "));
    assert!(!is_well_formed_code("12345"));
    assert!(!is_well_formed_code("12a456"));
    assert!(!is_well_formed_code("1234567"));
}
