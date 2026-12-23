use super::*;

#[test]
fn rolling_window_emits_only_new_bytes_instead_of_replaying_history() {
    let mut cursor = OutputCursor::default();
    assert_eq!(cursor.recovery(1, 6, "abcdef"), CursorDelta::Resync);
    for (end, window, new) in [
        (8, "cdefgh", "gh"),
        (10, "efghij", "ij"),
        (12, "ghijkl", "kl"),
    ] {
        assert_eq!(
            cursor.recovery(1, end, window),
            CursorDelta::Data(new.into())
        );
    }
    assert_eq!(cursor.recovery(1, 12, "ghijkl"), CursorDelta::Unchanged);
}

#[test]
fn reconnect_skips_queued_output_already_delivered_by_polling() {
    let mut cursor = OutputCursor::default();
    assert_eq!(
        cursor.stream(6, "abcdef"),
        CursorDelta::Data("abcdef".into())
    );
    assert_eq!(
        cursor.recovery(1, 10, "efghij"),
        CursorDelta::Data("ghij".into())
    );
    assert_eq!(cursor.stream(8, "gh"), CursorDelta::Unchanged);
    assert_eq!(cursor.stream(10, "ij"), CursorDelta::Unchanged);
    assert_eq!(cursor.stream(12, "ijkl"), CursorDelta::Data("kl".into()));
}

#[test]
fn announced_desync_does_not_trigger_another_replay_on_the_next_frame() {
    let mut cursor = OutputCursor::default();
    cursor.stream(6, "abcdef");
    cursor.reset(); // daemon desync is already forwarded to all views
    assert_eq!(cursor.stream(100, "new"), CursorDelta::Data("new".into()));
    assert_eq!(cursor.stream(104, "tail"), CursorDelta::Data("tail".into()));
}

#[test]
fn actual_byte_gap_recovers_once_then_resumes_incremental_output() {
    let mut cursor = OutputCursor::default();
    cursor.recovery(1, 6, "abcdef");
    assert_eq!(cursor.recovery(1, 20, "opqrst"), CursorDelta::Resync);
    assert_eq!(cursor.recovery(1, 20, "opqrst"), CursorDelta::Unchanged);
    assert_eq!(
        cursor.recovery(1, 22, "qrstuv"),
        CursorDelta::Data("uv".into())
    );
}

#[test]
fn checkpoint_rebase_and_utf8_use_byte_coordinates() {
    let mut cursor = OutputCursor::default();
    cursor.recovery(1, 6, "中文");
    assert_eq!(cursor.recovery(1, 10, "🙂"), CursorDelta::Data("🙂".into()));
    assert_eq!(cursor.recovery(1, 10, ""), CursorDelta::Unchanged);
    assert_eq!(cursor.recovery(1, 13, "好"), CursorDelta::Data("好".into()));
}

#[test]
fn changed_epoch_or_backwards_snapshot_requires_resync() {
    let mut cursor = OutputCursor::default();
    cursor.recovery(1, 6, "abcdef");
    assert_eq!(cursor.recovery(2, 9, "new epoch"), CursorDelta::Resync);
    assert_eq!(cursor.recovery(2, 3, "new"), CursorDelta::Resync);
    assert_eq!(cursor.recovery(2, 3, "new"), CursorDelta::Unchanged);
}

#[test]
fn invalid_byte_boundary_does_not_panic_or_emit_broken_unicode() {
    let mut cursor = OutputCursor::default();
    cursor.stream(1, "x");
    assert_eq!(cursor.stream(3, "中"), CursorDelta::Resync);
    cursor.reset();
    assert_eq!(cursor.stream(1, "中文"), CursorDelta::Resync);
}
