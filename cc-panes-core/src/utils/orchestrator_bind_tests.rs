use super::*;

#[test]
fn only_the_recent_launch_window_counts() {
    let mut kinds = vec!["local"; WSL_SIGNAL_RECENT_LAUNCHES];
    assert!(!recent_launches_signal_wsl(kinds.iter().copied()));
    kinds.push("wsl"); // the 501st most recent launch
    assert!(!recent_launches_signal_wsl(kinds.iter().copied()));
    kinds[WSL_SIGNAL_RECENT_LAUNCHES - 1] = "wsl";
    assert!(recent_launches_signal_wsl(kinds.iter().copied()));
}
