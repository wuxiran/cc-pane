use super::*;

#[test]
fn legacy_logical_position_converts_once_to_physical() {
    let mut settings = CCChanSettings {
        window_x: Some(100.0),
        window_y: Some(50.0),
        ..CCChanSettings::default()
    };
    assert_eq!(
        stored_physical_position(&settings, 2.0),
        Some((200.0, 100.0))
    );
    settings.window_pos_physical = true;
    assert_eq!(
        stored_physical_position(&settings, 2.0),
        Some((100.0, 50.0))
    );
    settings.window_x = None;
    assert_eq!(stored_physical_position(&settings, 2.0), None);
}
