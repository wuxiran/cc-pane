use super::*;
use crate::models::MeshAddressSource;

fn repo() -> MeshPeerRepository {
    MeshPeerRepository::new(Arc::new(Database::new_in_memory().expect("db")))
}

#[test]
fn upsert_get_list_delete_roundtrip() {
    let repo = repo();
    assert!(repo.get("d1").unwrap().is_none());
    let mut record = MeshPeerRecord {
        device_id: "d1".into(),
        instance_id: Some("inst".into()),
        ..Default::default()
    };
    record.merge_address("http://192.168.1.5:18080", MeshAddressSource::Lan);
    repo.upsert(&record).unwrap();
    record.preferred_url = Some("http://192.168.1.5:18080".into());
    record.last_seen_at = Some("2026-01-01T00:00:00Z".into());
    repo.upsert(&record).unwrap();
    let loaded = repo.get("d1").unwrap().unwrap();
    assert_eq!(loaded.instance_id.as_deref(), Some("inst"));
    assert_eq!(loaded.addresses.len(), 1);
    assert_eq!(loaded.preferred_url, record.preferred_url);
    assert!(!loaded.updated_at.is_empty());
    assert_eq!(repo.list().unwrap().len(), 1);
    repo.delete("d1").unwrap();
    assert!(repo.list().unwrap().is_empty());
}
