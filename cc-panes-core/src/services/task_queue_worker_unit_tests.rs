use super::next_scan_batch;

#[test]
fn bounded_scan_rotates_without_starving_tail_sessions() {
    let sessions = (0..5)
        .map(|index| format!("pty-{index}"))
        .collect::<Vec<_>>();
    let mut cursor = 0;

    assert_eq!(
        next_scan_batch(&sessions, &mut cursor, 2),
        vec!["pty-0", "pty-1"]
    );
    assert_eq!(
        next_scan_batch(&sessions, &mut cursor, 2),
        vec!["pty-2", "pty-3"]
    );
    assert_eq!(
        next_scan_batch(&sessions, &mut cursor, 2),
        vec!["pty-4", "pty-0"]
    );
}
