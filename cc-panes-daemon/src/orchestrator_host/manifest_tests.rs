use super::*;

#[test]
fn token_is_reused_from_a_retired_manifest_and_generated_only_when_missing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let generated = session_token(dir.path());
    assert_eq!(generated.len(), 32);
    assert!(generated.chars().all(|c| c.is_ascii_hexdigit()));

    let identity = HostIdentity {
        pid: 4242,
        started_at: 7,
    };
    publish(
        dir.path(),
        manifest_value(47999, "kept-token", "bridge", identity),
    )
    .expect("publish");
    assert!(retire(dir.path(), identity).expect("retire"));
    assert_eq!(session_token(dir.path()), "kept-token");
}

#[test]
fn retire_only_touches_its_own_term() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ours = HostIdentity {
        pid: 1,
        started_at: 10,
    };
    publish(dir.path(), manifest_value(47999, "t", "b", ours)).expect("publish");
    let other_term = HostIdentity {
        pid: 1,
        started_at: 11,
    };
    assert!(!retire(dir.path(), other_term).expect("retire"));
    assert!(orchestrator_manifest::read_active_endpoint(dir.path()).is_some());
    assert!(retire(dir.path(), ours).expect("retire"));
    assert!(orchestrator_manifest::read_active_endpoint(dir.path()).is_none());
}

#[test]
fn foreign_host_needs_a_live_foreign_manifest_and_a_matching_probe() {
    let dir = tempfile::tempdir().expect("tempdir");
    let yes = |_: u16, _: &Path| true;
    let no = |_: u16, _: &Path| false;
    assert!(!foreign_host_live(dir.path(), 1, &yes), "no manifest");

    let foreign = HostIdentity {
        pid: 2,
        started_at: 5,
    };
    publish(dir.path(), manifest_value(47999, "t", "b", foreign)).expect("publish");
    assert!(foreign_host_live(dir.path(), 1, &yes));
    assert!(!foreign_host_live(dir.path(), 1, &no), "probe failed");
    assert!(!foreign_host_live(dir.path(), 2, &yes), "our own manifest");
    retire(dir.path(), foreign).expect("retire");
    assert!(!foreign_host_live(dir.path(), 1, &yes), "retired");
}
