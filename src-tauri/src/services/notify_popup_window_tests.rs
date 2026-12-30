use super::*;

fn area(scale: f64) -> WorkArea {
    // 1440x900 逻辑像素的屏，顶部 25 菜单栏
    WorkArea {
        x: 0,
        y: (25.0 * scale) as i32,
        width: (1440.0 * scale) as u32,
        height: (875.0 * scale) as u32,
        scale,
    }
}

#[test]
fn top_right_geometry_on_retina() {
    let g = popup_geometry(area(2.0), 200.0, PopupAnchor::TopRight);
    assert_eq!(g.width, POPUP_WIDTH);
    assert_eq!(g.height, 200.0);
    assert_eq!(g.x, ((1440.0 - POPUP_WIDTH - POPUP_MARGIN) * 2.0) as i32);
    assert_eq!(g.y, ((25.0 + POPUP_MARGIN) * 2.0) as i32);
}

#[test]
fn bottom_right_grows_upwards() {
    let small = popup_geometry(area(1.0), 100.0, PopupAnchor::BottomRight);
    let tall = popup_geometry(area(1.0), 300.0, PopupAnchor::BottomRight);
    assert_eq!(small.y, (25.0 + 875.0 - 100.0 - POPUP_MARGIN) as i32);
    assert_eq!(small.y - tall.y, 200);
    assert_eq!(small.x, tall.x);
}

#[test]
fn height_is_clamped_to_work_area() {
    let g = popup_geometry(area(1.0), 5_000.0, PopupAnchor::TopRight);
    assert_eq!(g.height, 875.0 - 2.0 * POPUP_MARGIN);
    let tiny = popup_geometry(area(1.0), 3.0, PopupAnchor::TopRight);
    assert_eq!(tiny.height, MIN_HEIGHT);
    let nan = popup_geometry(area(1.0), f64::NAN, PopupAnchor::TopRight);
    assert_eq!(nan.height, INITIAL_HEIGHT);
}

#[test]
fn secondary_monitor_offset_is_respected() {
    let secondary = WorkArea {
        x: -1920,
        y: 0,
        width: 1920,
        height: 1040,
        scale: 1.0,
    };
    let g = popup_geometry(secondary, 120.0, PopupAnchor::TopRight);
    assert_eq!(g.x, -1920 + (1920.0 - POPUP_WIDTH - POPUP_MARGIN) as i32);
    assert_eq!(g.y, POPUP_MARGIN as i32);
}

#[test]
fn narrow_screen_shrinks_width() {
    let narrow = WorkArea {
        x: 0,
        y: 0,
        width: 300,
        height: 600,
        scale: 1.0,
    };
    let g = popup_geometry(narrow, 100.0, PopupAnchor::TopRight);
    assert_eq!(g.width, 300.0 - 2.0 * POPUP_MARGIN);
    assert_eq!(g.x, POPUP_MARGIN as i32);
}

#[test]
fn anchor_avoids_system_notification_corner() {
    if cfg!(target_os = "macos") {
        assert_eq!(default_anchor(), PopupAnchor::BottomRight);
    } else {
        assert_eq!(default_anchor(), PopupAnchor::TopRight);
    }
}

#[test]
fn cards_wait_only_while_main_window_is_on_another_desktop() {
    assert!(should_hold(false, || true));
    assert!(!should_hold(false, || false));
    // 跟随桌面时不受主窗口位置影响，也不必去查
    assert!(!should_hold(true, || unreachable!()));
}
