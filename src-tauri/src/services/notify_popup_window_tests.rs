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

const PINNED_HERE: PopupDesktop = PopupDesktop {
    here: true,
    everywhere: false,
};
const PINNED_ELSEWHERE: PopupDesktop = PopupDesktop {
    here: false,
    everywhere: false,
};
const EVERYWHERE: PopupDesktop = PopupDesktop {
    here: true,
    everywhere: true,
};

#[test]
fn new_cards_stay_on_the_main_windows_desktop_while_it_is_visible() {
    assert_eq!(
        plan_desktop(false, MainDesktop::Here, None),
        DesktopPlan::Here
    );
    assert_eq!(
        plan_desktop(false, MainDesktop::Elsewhere, None),
        DesktopPlan::Hold
    );
    assert_eq!(
        plan_desktop(true, MainDesktop::Elsewhere, None),
        DesktopPlan::Everywhere
    );
}

#[test]
fn cards_show_on_every_desktop_while_the_main_window_is_hidden() {
    for popup in [None, Some(PINNED_HERE), Some(PINNED_ELSEWHERE)] {
        assert_eq!(
            plan_desktop(false, MainDesktop::Nowhere, popup),
            DesktopPlan::Everywhere
        );
    }
}

#[test]
fn cards_follow_the_main_window_to_another_desktop() {
    // 主窗口搬到眼前，卡片还留在旧桌面 / 之前在所有桌面显示
    for popup in [PINNED_ELSEWHERE, EVERYWHERE] {
        assert_eq!(
            plan_desktop(false, MainDesktop::Here, Some(popup)),
            DesktopPlan::Here
        );
    }
    // 主窗口去了别处，卡片不留在眼前
    for popup in [PINNED_HERE, EVERYWHERE] {
        assert_eq!(
            plan_desktop(false, MainDesktop::Elsewhere, Some(popup)),
            DesktopPlan::Hold
        );
    }
}

#[test]
fn a_correctly_placed_card_window_is_left_alone() {
    for (follow, main, popup) in [
        (false, MainDesktop::Here, PINNED_HERE),
        (false, MainDesktop::Elsewhere, PINNED_ELSEWHERE),
        (false, MainDesktop::Nowhere, EVERYWHERE),
        (true, MainDesktop::Here, EVERYWHERE),
        (true, MainDesktop::Elsewhere, EVERYWHERE),
    ] {
        assert_eq!(
            plan_desktop(follow, main, Some(popup)),
            DesktopPlan::Keep,
            "{follow} {main:?} {popup:?}"
        );
    }
}
