use super::*;

#[test]
#[should_panic(expected = "production port")]
fn binding_a_production_port_in_a_test_panics() {
    let _ = bind("127.0.0.1", PRODUCTION_PORTS[0]);
}

#[test]
fn the_production_ports_are_the_ones_users_run() {
    assert!(PRODUCTION_PORTS
        .contains(&cc_panes_core::utils::orchestrator_manifest::ORCHESTRATOR_FIXED_PORT));
}
