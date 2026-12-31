use super::*;

#[test]
fn goes_to_the_tray_only_at_login_with_close_to_tray_and_a_tray() {
    assert_eq!(login_window(true, true, true), LoginWindow::Tray);
    assert_eq!(login_window(true, false, true), LoginWindow::Background);
    assert_eq!(login_window(true, true, false), LoginWindow::Background);
    for (close_to_tray, has_tray) in [(true, true), (false, true), (true, false)] {
        assert_eq!(
            login_window(false, close_to_tray, has_tray),
            LoginWindow::Normal
        );
    }
}

#[test]
fn login_window_config_never_takes_focus_and_hides_only_for_the_tray() {
    for (mode, focus, visible) in [
        (LoginWindow::Normal, true, true),
        (LoginWindow::Background, false, true),
        (LoginWindow::Tray, false, false),
    ] {
        let mut window = tauri::utils::config::WindowConfig::default();
        apply_to_config(mode, &mut window);
        assert_eq!((window.focus, window.visible), (focus, visible), "{mode:?}");
    }
}

#[test]
fn only_a_login_launch_settles_and_only_for_a_few_seconds() {
    let (soon, later) = (Duration::from_secs(1), SETTLE + Duration::from_secs(1));
    assert!(!is_settling(LoginWindow::Normal, soon));
    for mode in [LoginWindow::Background, LoginWindow::Tray] {
        assert!(is_settling(mode, soon), "{mode:?}");
        assert!(!is_settling(mode, later), "{mode:?}");
    }
}
