use cc_panes_core::services::AutomaticWriteAuthority;

use super::validate_session_facts;

#[test]
fn session_validation_requires_a_cli_binding() {
    let missing = validate_session_facts(
        None,
        true,
        AutomaticWriteAuthority::ExclusiveInProcess,
        false,
    )
    .unwrap_err();
    assert_eq!(missing.code(), Some("SESSION_NOT_FOUND"));

    let shell = validate_session_facts(
        Some("none"),
        true,
        AutomaticWriteAuthority::ExclusiveInProcess,
        false,
    )
    .unwrap_err();
    assert_eq!(shell.code(), Some("SESSION_NOT_FOUND"));
}

#[test]
fn mutation_validation_requires_live_owned_session() {
    let exited = validate_session_facts(
        Some("claude"),
        false,
        AutomaticWriteAuthority::ExclusiveInProcess,
        true,
    )
    .unwrap_err();
    assert_eq!(exited.code(), Some("SESSION_NOT_WRITABLE"));

    let lost_lease = validate_session_facts(
        Some("claude"),
        true,
        AutomaticWriteAuthority::Unavailable,
        true,
    )
    .unwrap_err();
    assert_eq!(lost_lease.code(), Some("SESSION_NOT_WRITABLE"));
}
