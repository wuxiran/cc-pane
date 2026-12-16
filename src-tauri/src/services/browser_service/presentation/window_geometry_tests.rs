use super::*;
#[test]
fn mini_is_top_right_at_logical_size_on_negative_high_dpi_monitor() {
    let area = WorkArea {
        position: PhysicalPosition::new(-2880, 48),
        size: PhysicalSize::new(2880, 1752),
        scale: 2.0,
    };
    let plan = window_plan(BrowserWindowMode::Mini, area, PhysicalSize::new(0, 0), None).unwrap();
    assert_eq!(plan.size, PhysicalSize::new(960, 600));
    assert_eq!(plan.position, PhysicalPosition::new(-992, 80));
    assert_eq!(plan.minimum, PhysicalSize::new(560, 360));
}
#[test]
fn small_work_area_clamps_window_and_minimum_with_real_decorations() {
    let area = WorkArea {
        position: PhysicalPosition::new(100, 200),
        size: PhysicalSize::new(320, 240),
        scale: 1.0,
    };
    let frame = PhysicalSize::new(12, 32);
    for mode in [BrowserWindowMode::Mini, BrowserWindowMode::Window] {
        let plan = window_plan(mode, area, frame, None).unwrap();
        assert!(plan.size.width + frame.width < area.size.width);
        assert!(plan.size.height + frame.height < area.size.height);
        assert!(plan.minimum.width <= plan.size.width && plan.minimum.height <= plan.size.height);
        assert!(plan.position.x >= area.position.x && plan.position.y >= area.position.y);
    }
}
#[test]
fn normal_mode_restores_size_and_clamps_old_monitor_position() {
    let area = WorkArea {
        position: PhysicalPosition::new(0, 24),
        size: PhysicalSize::new(1440, 876),
        scale: 1.0,
    };
    let restore = WindowGeometry {
        position: PhysicalPosition::new(-1800, 50),
        width: 800.0,
        height: 600.0,
    };
    let plan = window_plan(
        BrowserWindowMode::Window,
        area,
        PhysicalSize::new(0, 28),
        Some(restore),
    )
    .unwrap();
    assert_eq!(plan.size, PhysicalSize::new(800, 600));
    assert_eq!(plan.position, PhysicalPosition::new(16, 50));
}
#[test]
fn embedded_and_invalid_monitor_data_cannot_move_a_window() {
    let mut area = WorkArea {
        position: PhysicalPosition::new(0, 0),
        size: PhysicalSize::new(1000, 800),
        scale: 1.0,
    };
    assert!(window_plan(
        BrowserWindowMode::Embedded,
        area,
        PhysicalSize::new(0, 0),
        None
    )
    .is_err());
    area.scale = f64::NAN;
    assert!(window_plan(BrowserWindowMode::Mini, area, PhysicalSize::new(0, 0), None).is_err());
}
