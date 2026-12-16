use super::*;

#[test]
fn healthy_by_default() {
    let health = StorageHealth::new();
    assert!(!health.is_degraded());
    assert_eq!(health.snapshot(), StorageHealthSnapshot::default());
}

#[test]
fn records_each_fallback_with_path_and_error() {
    let health = StorageHealth::new();
    health.record_fallback(
        StorageComponent::Database,
        Path::new("/data/cc-panes.db"),
        "database is locked",
    );
    health.record_fallback(
        StorageComponent::Memory,
        Path::new("/data/memory.db"),
        "permission denied",
    );

    let snapshot = health.snapshot();
    assert!(snapshot.degraded);
    assert!(health.is_degraded());
    assert_eq!(snapshot.fallbacks.len(), 2);
    assert_eq!(snapshot.fallbacks[0].component, StorageComponent::Database);
    assert_eq!(snapshot.fallbacks[0].path, "/data/cc-panes.db");
    assert_eq!(snapshot.fallbacks[0].error, "database is locked");
    assert_eq!(snapshot.fallbacks[1].component, StorageComponent::Memory);
}

#[test]
fn serializes_camel_case_for_frontend() {
    let health = StorageHealth::new();
    health.record_fallback(StorageComponent::Memory, Path::new("/m.db"), "boom");
    let json = serde_json::to_value(health.snapshot()).expect("serialize");
    assert_eq!(json["degraded"], true);
    assert_eq!(json["fallbacks"][0]["component"], "memory");
    assert_eq!(json["fallbacks"][0]["path"], "/m.db");
    assert_eq!(json["fallbacks"][0]["error"], "boom");
}
