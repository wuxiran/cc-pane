use super::*;
#[test]
fn sampling_gaps_are_bounded_and_old_snapshots_remain_readable() {
    let mut sample = FrontendSnapshot::default();
    sample.sampling_gap_ms = 60_000.0;
    assert!(sample.validate().is_ok());
    sample.sampling_gap_ms = f64::INFINITY;
    assert!(sample.validate().is_err());
    let mut old = serde_json::to_value(FrontendSnapshot::default()).unwrap();
    old.as_object_mut().unwrap().remove("samplingGapMs");
    assert_eq!(
        serde_json::from_value::<FrontendSnapshot>(old)
            .unwrap()
            .sampling_gap_ms,
        0.0
    );
}
#[test]
fn rejects_unbounded_or_content_bearing_input() {
    let mut sample = FrontendSnapshot {
        terminals: vec![TerminalMetric::default(); 33],
        ..Default::default()
    };
    assert!(sample.validate().is_err());
    sample.terminals = vec![TerminalMetric {
        session_id: Some("Bearer secret".into()),
        ..Default::default()
    }];
    assert!(sample.validate().is_err());
    sample.terminals.clear();
    sample.timer_lag_ms = f64::NAN;
    assert!(sample.validate().is_err());
    let mut json = serde_json::to_value(FrontendSnapshot::default()).unwrap();
    json["terminalOutput"] = "private text".into();
    assert!(serde_json::from_value::<FrontendSnapshot>(json).is_err());
}
