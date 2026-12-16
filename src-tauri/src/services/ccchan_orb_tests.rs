use super::*;

#[test]
fn collapsed_layout_is_orb_sized() {
    let layout = OrbLayout::collapsed();
    assert!(!layout.expanded);
    assert_eq!((layout.width, layout.height), (ORB_WINDOW, ORB_WINDOW));
    let json = serde_json::to_value(layout).unwrap();
    assert_eq!(json["orbX"], 0.0);
    assert_eq!(json["alignRight"], false);
}
