use super::*;

fn scan(detector: &mut CsiModeDetector, bytes: &[u8]) -> Vec<CsiModeSignal> {
    let mut signals = Vec::new();
    detector.process(bytes, |signal| signals.push(signal));
    signals
}

#[test]
fn detects_paste_ready_enable_and_disable() {
    let mut detector = CsiModeDetector::new();

    assert_eq!(
        scan(&mut detector, b"\x1b[?2004h\x1b[?2004l"),
        [
            CsiModeSignal::PasteReady(true),
            CsiModeSignal::PasteReady(false)
        ]
    );
}

#[test]
fn detects_sequence_split_across_chunks() {
    let mut detector = CsiModeDetector::new();

    assert!(scan(&mut detector, b"prefix\x1b[").is_empty());
    assert!(scan(&mut detector, b"?20").is_empty());
    assert_eq!(
        scan(&mut detector, b"04h suffix"),
        [CsiModeSignal::PasteReady(true)]
    );
}

#[test]
fn reports_alternate_buffer_exit_for_ready_reset() {
    let mut detector = CsiModeDetector::new();

    assert_eq!(
        scan(&mut detector, b"\x1b[?2004h\x1b[?1049l"),
        [
            CsiModeSignal::PasteReady(true),
            CsiModeSignal::AlternateBufferExited
        ]
    );
}

#[test]
fn ignores_unrelated_private_modes() {
    let mut detector = CsiModeDetector::new();

    assert!(scan(&mut detector, b"\x1b[?25h\x1b[?1004l").is_empty());
}
