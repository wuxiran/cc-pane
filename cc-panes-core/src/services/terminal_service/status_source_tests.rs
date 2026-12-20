//! 状态来源（`StatusSource`）在查询结果里的推导。
use super::*;

fn info(status: SessionStatus, store: &StatusSourceStore) -> SessionStatusInfo {
    build_session_status_info(
        "s1".to_string(),
        status,
        0,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        Some(store),
    )
}

fn store_with(source: StatusSource) -> StatusSourceStore {
    let store: StatusSourceStore = Arc::new(parking_lot::RwLock::new(HashMap::new()));
    note_status_source(&store, "s1", source);
    store
}

#[test]
fn source_comes_from_the_store() {
    let store = store_with(StatusSource::PtyWeak);
    let got = info(SessionStatus::WaitingInput, &store);
    assert_eq!(got.status_source, Some(StatusSource::PtyWeak));
    let store = store_with(StatusSource::Hook);
    assert_eq!(
        info(SessionStatus::Thinking, &store).status_source,
        Some(StatusSource::Hook)
    );
}

#[test]
fn exited_is_always_a_process_fact() {
    let store = store_with(StatusSource::Hook);
    assert_eq!(
        info(SessionStatus::Exited, &store).status_source,
        Some(StatusSource::Process)
    );
}

#[test]
fn unknown_session_has_no_source() {
    let store: StatusSourceStore = Arc::new(parking_lot::RwLock::new(HashMap::new()));
    assert_eq!(info(SessionStatus::Idle, &store).status_source, None);
}

#[test]
fn serializes_camel_case_and_skips_none() {
    let store = store_with(StatusSource::PtyWeak);
    let json = serde_json::to_value(info(SessionStatus::WaitingInput, &store)).unwrap();
    assert_eq!(json["statusSource"], "ptyWeak");
    let empty: StatusSourceStore = Arc::new(parking_lot::RwLock::new(HashMap::new()));
    let json = serde_json::to_value(info(SessionStatus::Idle, &empty)).unwrap();
    assert!(json.get("statusSource").is_none());
}
