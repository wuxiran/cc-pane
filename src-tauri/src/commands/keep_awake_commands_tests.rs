use super::*;

fn status(holding: bool) -> KeepAwakeStatus {
    KeepAwakeStatus {
        enabled: true,
        holding,
        busy_count: usize::from(holding),
    }
}

#[test]
fn holding_when_either_side_holds() {
    assert!(combine_report(true, status(false), Some(status(true))).holding);
    assert!(combine_report(true, status(true), None).holding);
    assert!(!combine_report(true, status(false), Some(status(false))).holding);
    assert!(!combine_report(true, status(false), None).holding);
}

#[test]
fn report_serializes_camel_case() {
    let json = serde_json::to_value(combine_report(true, status(true), None)).unwrap();
    assert_eq!(json["app"]["busyCount"], 1);
    assert!(json["daemon"].is_null());
}
