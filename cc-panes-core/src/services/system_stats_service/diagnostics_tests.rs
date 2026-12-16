use super::*;
#[test]
fn classification_never_serializes_command_line_secrets() {
    let process = DiagnosticProcess {
        pid: 3,
        role: role(
            3,
            1,
            Some(2),
            "msedgewebview2 --type=renderer --token=SECRET",
        ),
        resident_bytes: 5,
        private_bytes: Some(4),
        cpu_percent: None,
    };
    let json = serde_json::to_string(&process).unwrap();
    assert!(json.contains("renderer"));
    assert!(!json.contains("SECRET"));
    assert!(!json.contains("command"));
    assert_eq!(role(1, 1, Some(2), ""), "app");
    assert_eq!(role(2, 1, Some(2), ""), "daemon");
}
