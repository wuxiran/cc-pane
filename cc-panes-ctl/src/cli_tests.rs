use super::ControlKey;

#[test]
fn control_keys_are_real_terminal_bytes() {
    assert_eq!(ControlKey::Esc.bytes().as_bytes(), &[0x1b]);
    assert_eq!(ControlKey::CtrlC.bytes().as_bytes(), &[0x03]);
    assert_eq!(ControlKey::CtrlD.bytes().as_bytes(), &[0x04]);
    assert_eq!(ControlKey::Cr.bytes().as_bytes(), &[0x0d]);
}
