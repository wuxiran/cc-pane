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

fn base(mode: &str, wsl: Option<Result<Option<String>, String>>) -> OrchestratorBindDecision {
    decide_bind(mode, wsl, None)
}

#[test]
fn remote_callers_off_keeps_every_decision_identical() {
    let cases = [
        base("auto", Some(Ok(None))),
        base("auto", Some(Ok(Some("workspace 'w'".into())))),
        base("auto", Some(Err("boom".into()))),
        base("loopback", None),
        base("all", None),
    ];
    for decision in cases {
        let exposure = expose_for_remote_callers(decision.clone(), false);
        assert!(!exposure.guest_only_remote);
        assert_eq!(exposure.decision.host, decision.host);
        assert_eq!(exposure.decision.reason, decision.reason);
        assert_eq!(exposure.decision.mode, decision.mode);
    }
}

#[test]
fn remote_callers_open_loopback_decisions_with_guest_only_rule() {
    for decision in [base("auto", Some(Ok(None))), base("loopback", None)] {
        let exposure = expose_for_remote_callers(decision.clone(), true);
        assert_eq!(exposure.decision.host, ALL_INTERFACES_HOST);
        assert_eq!(exposure.decision.mode, decision.mode);
        assert!(exposure.decision.reason.contains("allowRemoteCallers"));
        assert!(exposure.guest_only_remote);
    }
}

#[test]
fn remote_callers_leave_already_open_decisions_unrestricted() {
    for decision in [
        base("all", None),
        base("auto", Some(Ok(Some("launch history".into())))),
        base("auto", Some(Err("boom".into()))),
    ] {
        let exposure = expose_for_remote_callers(decision.clone(), true);
        assert_eq!(exposure.decision.host, ALL_INTERFACES_HOST);
        assert_eq!(exposure.decision.reason, decision.reason);
        assert!(!exposure.guest_only_remote);
    }
}
