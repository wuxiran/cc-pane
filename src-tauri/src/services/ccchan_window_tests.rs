use super::*;

fn area(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[test]
fn window_size_is_fixed_per_pet_size() {
    assert_eq!(window_size_for(120.0), (280.0, 278.0));
    assert_eq!(window_size_for(240.0), (280.0, 398.0));
    assert_eq!(window_size_for(80.0).0, 280.0);
}

#[test]
fn orb_window_is_smaller_than_pet_window() {
    assert_eq!(
        window_size_for_appearance(CCChanAppearance::Orb, 240.0),
        (ORB_WINDOW, ORB_WINDOW)
    );
    assert_eq!(
        window_size_for_appearance(CCChanAppearance::Pet, 120.0),
        window_size_for(120.0)
    );
}

#[test]
fn orb_expands_toward_screen_center_and_keeps_orb_in_place() {
    let areas = [area(0.0, 0.0, 1000.0, 800.0)];
    // 左上：向右下展开，球格就在窗口左上角。
    let p = orb_expanded_placement(area(100.0, 100.0, 84.0, 84.0), 200.0, 1.0, &areas);
    assert!(!p.align_right && !p.open_up);
    assert_eq!((p.window.x, p.window.y), (100.0, 100.0));
    assert_eq!((p.orb_x, p.orb_y), (0.0, 0.0));
    // 右下：右对齐、向上展开；球格偏移指向窗口右下角。
    let p = orb_expanded_placement(area(900.0, 700.0, 84.0, 84.0), 200.0, 1.0, &areas);
    assert!(p.align_right && p.open_up);
    assert_eq!(p.window.x + p.orb_x, 900.0);
    assert_eq!(p.window.y + p.orb_y, 700.0);
    assert_eq!(p.orb_x, ORB_PANEL_WIDTH - ORB_WINDOW);
}

#[test]
fn orb_expansion_scales_and_clamps_panel_height() {
    let areas = [area(0.0, 0.0, 4000.0, 3000.0)];
    let p = orb_expanded_placement(area(100.0, 100.0, 168.0, 168.0), 10_000.0, 2.0, &areas);
    assert_eq!(p.window.width, ORB_PANEL_WIDTH * 2.0);
    assert_eq!(
        p.window.height,
        (ORB_WINDOW + ORB_PANEL_GAP + ORB_PANEL_MAX_HEIGHT) * 2.0
    );
}

#[test]
fn appearance_switch_keeps_bottom_center() {
    let areas = [area(0.0, 0.0, 1000.0, 800.0)];
    let r = reanchor_bottom_center(area(300.0, 300.0, 280.0, 278.0), 84.0, 84.0, &areas);
    assert_eq!((r.x, r.y), (398.0, 494.0));
}

#[test]
fn reveal_gate_waits_for_ready_then_shows_once() {
    let mut gate = RevealGate::default();
    let generation = gate.reset();
    assert!(!gate.request_show());
    assert!(gate.mark_ready());
    assert!(!gate.take_timeout(generation));
    assert!(gate.request_show());
}

#[test]
fn reveal_gate_timeout_fires_only_for_current_generation() {
    let mut gate = RevealGate::default();
    let stale = gate.reset();
    assert!(!gate.request_show());
    let current = gate.reset();
    assert!(!gate.request_show());
    assert!(!gate.take_timeout(stale));
    assert!(gate.take_timeout(current));
    assert!(!gate.take_timeout(current));
}

#[test]
fn fit_keeps_window_inside_and_negative_monitor_keeps_origin() {
    let areas = [area(0.0, 24.0, 1440.0, 816.0)];
    let r = fit_window(1300.0, 710.0, 280.0, 278.0, &areas);
    assert_eq!((r.x, r.y), (1160.0, 562.0));
    let areas = [area(-1280.0, -100.0, 1280.0, 600.0)];
    let r = fit_window(-10.0, 450.0, 580.0, 800.0, &areas);
    assert_eq!(
        (r.x, r.y, r.width, r.height),
        (-580.0, -100.0, 580.0, 600.0)
    );
}

#[test]
fn mixed_dpi_monitors_choose_nearest_physical_area() {
    // 左 1x 1920 宽，右 2x（物理 3840 宽）紧邻：物理坐标里没有缝隙。
    let areas = [
        area(0.0, 0.0, 1920.0, 1080.0),
        area(1920.0, 0.0, 3840.0, 2160.0),
    ];
    let r = fit_window(3000.0, 1500.0, 560.0, 556.0, &areas);
    assert_eq!((r.x, r.y), (3000.0, 1500.0));
}

#[test]
fn snap_pulls_window_to_close_edges_only() {
    let areas = [area(0.0, 0.0, 1000.0, 800.0)];
    let snapped = snap_window(area(10.0, 300.0, 200.0, 200.0), &areas, 24.0);
    assert_eq!((snapped.x, snapped.y), (0.0, 300.0));
    let snapped = snap_window(area(500.0, 590.0, 200.0, 200.0), &areas, 24.0);
    assert_eq!((snapped.x, snapped.y), (500.0, 600.0));
    let free = snap_window(area(400.0, 300.0, 200.0, 200.0), &areas, 24.0);
    assert_eq!((free.x, free.y), (400.0, 300.0));
}

#[test]
fn hit_test_converts_physical_cursor_with_window_scale() {
    let regions = [area(80.0, 150.0, 120.0, 120.0)];
    // 2x：窗口原点 (1000,1000)，光标物理 (1000+100*2, 1000+200*2) → CSS (100,200)。
    assert!(hit_test(&regions, (1200.0, 1400.0), (1000.0, 1000.0), 2.0));
    assert!(!hit_test(&regions, (1010.0, 1010.0), (1000.0, 1000.0), 2.0));
    assert!(!hit_test(&[], (1200.0, 1400.0), (1000.0, 1000.0), 2.0));
}
