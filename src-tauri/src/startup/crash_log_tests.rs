use super::{format_raw_frame, MAX_RAW_FRAMES};

#[test]
fn frame_with_module_is_written_as_module_plus_offset() {
    assert_eq!(
        format_raw_frame(
            3,
            0x7ff6_1234_5678,
            Some((0x7ff6_1230_0000, "cc-panes.exe"))
        ),
        "  #003 cc-panes.exe+0x45678 (ip=0x7ff612345678)"
    );
}

#[test]
fn frame_without_module_keeps_the_absolute_address() {
    assert_eq!(format_raw_frame(0, 0xdead, None), "  #000 ? (ip=0xdead)");
}

#[test]
fn address_below_the_module_base_is_not_turned_into_a_bogus_offset() {
    assert_eq!(
        format_raw_frame(1, 0x10, Some((0x20, "x.dll"))),
        "  #001 ? (ip=0x10)"
    );
}

#[test]
fn frame_cap_is_far_above_a_normal_panic_stack() {
    assert!(MAX_RAW_FRAMES >= 64);
}
