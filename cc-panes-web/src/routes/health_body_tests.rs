use super::health_body;
use cc_panes_core::models::storage_health::{StorageComponent, StorageHealth};

#[test]
fn reports_storage_degraded_without_leaking_details() {
    let storage = StorageHealth::new();
    let access = crate::db_access::DbAccess::unrestricted();
    let body = health_body(&storage, &access);
    assert_eq!(body["storageDegraded"], false);
    assert_eq!(body["dbReadOnly"], false);
    assert!(body["schemaVersion"].is_null());

    storage.record_fallback(
        StorageComponent::Memory,
        std::path::Path::new("/secret/memory.db"),
        "locked",
    );
    let body = health_body(&storage, &access);
    assert_eq!(body["ok"], true);
    assert_eq!(body["storageDegraded"], true);
    assert!(!body.to_string().contains("/secret/memory.db"));
}
