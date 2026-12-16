use super::*;

#[test]
fn gate_change_detection_only_fires_on_gated_keys() {
    let base = AppSettings::default();
    let mut toggled = AppSettings::default();
    toggled.performance.heavy_gate_enabled = true;
    assert!(skill_gate_changed(&base, &toggled));

    let mut unrelated = AppSettings::default();
    unrelated.performance.heavy_gate_timeout_secs = 42;
    assert!(!skill_gate_changed(&base, &unrelated));
}
