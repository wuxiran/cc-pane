//! 两张会话表（host / meta）成对增删的不变量。

use super::super::test_session_tests::TestSession;
use super::super::tests::terminal_service_for_test;
use super::*;

fn table_sizes(service: &TerminalService) -> (usize, usize) {
    let tables = service.lock_session_tables_recover();
    (tables.host.len(), tables.meta.len())
}

fn install(service: &TerminalService, session_id: &str) {
    TestSession::recording(Arc::new(Mutex::new(Vec::new()))).install(service, session_id);
}

#[test]
fn install_populates_both_tables() {
    let (service, _dir) = terminal_service_for_test();
    install(&service, "a");
    install(&service, "b");
    assert_eq!(table_sizes(&service), (2, 2));
    assert!(service.lock_session_tables_recover().get("a").is_some());
}

#[test]
fn kill_removes_both_halves() {
    let (service, _dir) = terminal_service_for_test();
    install(&service, "gone");
    install(&service, "kept");
    service.kill("gone").unwrap();
    assert_eq!(table_sizes(&service), (1, 1));
    let tables = service.lock_session_tables_recover();
    assert!(tables.get("gone").is_none());
    assert!(tables.get("kept").is_some());
}

#[test]
fn cleanup_all_drains_both_tables() {
    let (service, _dir) = terminal_service_for_test();
    install(&service, "a");
    install(&service, "b");
    service.cleanup_all();
    assert_eq!(table_sizes(&service), (0, 0));
}

#[test]
fn session_retire_hook_removes_both_halves_and_keeps_dead_buffer() {
    let (service, _dir) = terminal_service_for_test();
    install(&service, "retired");
    install(&service, "other");
    let mut hook = exit_hook::SessionRetireHook {
        sessions: Arc::clone(&service.sessions),
        session_meta: Arc::clone(&service.session_meta),
        dead_buffers: Arc::clone(&service.dead_buffers),
        input_mutexes: Arc::clone(&service.input_mutexes),
    };
    exit_hook::ExitHook::after_exit_event(
        &mut hook,
        &exit_hook::ExitCtx {
            session_id: "retired",
            pid: 7,
            waited_exit_code: Some(0),
            exit_code: 0,
        },
    );
    assert_eq!(table_sizes(&service), (1, 1));
    assert!(service.lock_session_tables_recover().get("other").is_some());
    assert!(service.dead_buffers.lock().unwrap().contains_key("retired"));
}

#[test]
fn remove_of_missing_session_is_none() {
    let (service, _dir) = terminal_service_for_test();
    assert!(service
        .lock_session_tables_recover()
        .remove("missing")
        .is_none());
}
