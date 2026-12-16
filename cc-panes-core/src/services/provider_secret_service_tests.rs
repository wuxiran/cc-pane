use super::*;

#[test]
fn memory_store_round_trips_and_deletes() {
    let store = ProviderSecretStore::memory();
    assert!(store.is_available());
    store.store("p/account/a/key", "sk-1").unwrap();
    assert_eq!(
        store.load("p/account/a/key").unwrap().as_deref(),
        Some("sk-1")
    );
    store.delete("p/account/a/key").unwrap();
    assert_eq!(store.load("p/account/a/key").unwrap(), None);
}

#[test]
fn unavailable_store_reports_unavailable_and_never_pretends_to_store() {
    let store = ProviderSecretStore::unavailable();
    assert!(!store.is_available());
    assert!(store.store("k", "v").is_err());
    assert!(store.load("k").is_err());
}

#[test]
fn temporary_values_take_precedence_and_are_dropped_by_a_real_store() {
    let store = ProviderSecretStore::memory();
    store.store("k", "persisted").unwrap();
    store.set_temporary(HashMap::from([("k".to_string(), "pushed".to_string())]));
    assert_eq!(store.load("k").unwrap().as_deref(), Some("pushed"));
    store.store("k", "rotated").unwrap();
    assert_eq!(store.load("k").unwrap().as_deref(), Some("rotated"));
}

#[test]
fn temporary_values_work_without_any_credential_store() {
    // daemon 侧：自己读不了钥匙串，也能用主程序推过来的值。
    let store = ProviderSecretStore::unavailable();
    store.set_temporary(HashMap::from([("k".to_string(), "pushed".to_string())]));
    assert_eq!(store.load("k").unwrap().as_deref(), Some("pushed"));
}

#[test]
fn entry_names_are_distinct_per_scope() {
    assert_eq!(account_secret_key("p", "a"), "p/account/a/key");
    assert_eq!(account_env_secret_key("p", "a", "X"), "p/account/a/env/X");
    assert_eq!(provider_env_secret_key("p", "X"), "p/env/X");
}
