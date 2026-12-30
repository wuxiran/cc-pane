use super::*;

fn secs(value: u64) -> Duration {
    Duration::from_secs(value)
}

/// 每秒 poll 一次，返回第一个变化和发生的秒数。
fn poll_until(
    detector: &mut HangDetector,
    start: Instant,
    range: std::ops::Range<u64>,
) -> Option<(u64, Change)> {
    range
        .into_iter()
        .find_map(|at| detector.poll(start + secs(at)).map(|change| (at, change)))
}

#[test]
fn reports_one_hang_and_its_full_length() {
    let start = Instant::now();
    let mut detector = HangDetector::default();
    detector.beat(start, true);
    assert_eq!(
        poll_until(&mut detector, start, 0..30),
        Some((8, Change::Hung { stalled: secs(8) }))
    );
    assert_eq!(poll_until(&mut detector, start, 9..40), None);
    detector.beat(start + secs(40), true);
    assert_eq!(
        detector.poll(start + secs(41)),
        Some(Change::Recovered { stalled: secs(40) })
    );
    assert_eq!(detector.poll(start + secs(42)), None);
}

#[test]
fn hidden_or_unloaded_pages_are_never_hung() {
    let start = Instant::now();
    let mut detector = HangDetector::default();
    assert_eq!(poll_until(&mut detector, start, 0..30), None);
    detector.beat(start + secs(30), true);
    detector.beat(start + secs(31), false);
    assert_eq!(poll_until(&mut detector, start, 31..90), None);
}

#[test]
fn sleep_is_not_a_hang_but_a_hang_after_waking_is() {
    let start = Instant::now();
    let mut detector = HangDetector::default();
    detector.beat(start, true);
    assert_eq!(detector.poll(start + secs(1)), None);
    // 监视线程自己也停了一小时
    assert_eq!(detector.poll(start + secs(3601)), None);
    assert_eq!(
        poll_until(&mut detector, start, 3602..3620),
        Some((3609, Change::Hung { stalled: secs(8) }))
    );
}

#[test]
fn keeps_only_the_newest_incidents_and_foreign_files() {
    let directory = tempfile::tempdir().unwrap();
    let touch = |name: String| std::fs::write(directory.path().join(name), "x").unwrap();
    for id in 1..=12u64 {
        touch(format!("hang-{id}.json"));
        touch(format!("hang-{id}-renderer-99.txt"));
    }
    touch("notes.txt".into());
    prune(directory.path());
    assert_eq!(incident_ids(directory.path()), (3..=12).collect::<Vec<_>>());
    assert!(!directory.path().join("hang-2-renderer-99.txt").exists());
    assert!(directory.path().join("notes.txt").exists());
}

#[test]
fn samples_the_app_and_the_busiest_renderers() {
    let process = |pid, role, cpu_percent| DiagnosticProcess {
        pid,
        role,
        resident_bytes: 0,
        private_bytes: None,
        cpu_percent,
    };
    let processes = [
        process(1, "daemon", Some(90.0)),
        process(2, "app", Some(1.0)),
        process(3, "renderer", None),
        process(4, "renderer", Some(0.5)),
        process(5, "renderer", Some(100.0)),
    ];
    assert_eq!(
        sample_targets(&processes),
        vec![("app", 2), ("renderer", 5), ("renderer", 4)]
    );
}
