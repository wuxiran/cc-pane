use super::*;

fn machines() -> Vec<Value> {
    vec![
        json!({"id": "a1", "name": "RTX 5090", "host": "192.168.2.9", "port": 22, "user": "a", "tags": ["gpu"]}),
        json!({"id": "b2", "name": "dup", "host": "h", "port": 2222}),
        json!({"id": "c3", "name": "Dup", "host": "h2", "port": 22}),
    ]
}

#[test]
fn resolves_by_id_then_case_insensitive_name() {
    assert_eq!(resolve_machine_id(&machines(), "a1").unwrap(), "a1");
    assert_eq!(resolve_machine_id(&machines(), "rtx 5090").unwrap(), "a1");
    assert!(resolve_machine_id(&machines(), "dup").is_err());
    assert!(resolve_machine_id(&machines(), "nope").is_err());
}

#[test]
fn labels() {
    let list = machines();
    assert_eq!(target_label(&list[0]), "a@192.168.2.9");
    assert_eq!(target_label(&list[1]), "h:2222");
    assert_eq!(tags_label(&list[0]), "gpu");
}
