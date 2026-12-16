use super::*;

fn message(id: &str, status: MeshMessageStatus) -> MeshMessage {
    MeshMessage {
        prompt_id: id.into(),
        trace_id: "t".into(),
        hops: 0,
        bot_id: "b".into(),
        chat_id: "bot-b".into(),
        status,
        policy: None,
        origin: "desktop".into(),
        from: MeshFrom::default(),
        reply: None,
        error: None,
        pending_permissions: vec![],
        created_at: 0,
        finished_at: None,
    }
}

#[test]
fn bounded_map_evicts_finished_first() {
    let map = BoundedMap::new(2);
    map.insert("a".into(), message("a", MeshMessageStatus::Running));
    map.insert("b".into(), message("b", MeshMessageStatus::Done));
    map.insert("c".into(), message("c", MeshMessageStatus::Queued));
    assert!(map.get("a").is_some(), "in-flight entry survives");
    assert!(map.get("b").is_none(), "finished entry evicted first");
    assert_eq!(
        map.list()
            .iter()
            .map(|m| m.prompt_id.as_str())
            .collect::<Vec<_>>(),
        ["c", "a"]
    );
    map.update("a", |m| m.status = MeshMessageStatus::Done);
    assert_eq!(map.get("a").unwrap().status, MeshMessageStatus::Done);
    assert_eq!(map.count_where(|m| !m.terminal()), 1);
}

#[test]
fn replace_if_present_does_not_resurrect_cleared_entries() {
    let map = BoundedMap::new(4);
    map.insert("a".into(), message("a", MeshMessageStatus::Running));
    assert!(map.replace_if_present("a", message("a", MeshMessageStatus::Done)));
    assert_eq!(map.get("a").unwrap().status, MeshMessageStatus::Done);
    map.remove("a");
    assert!(!map.replace_if_present("a", message("a", MeshMessageStatus::Done)));
    assert!(map.get("a").is_none());
    assert!(map.list().is_empty());
}

#[test]
fn message_serializes_camel_case() {
    let value = serde_json::to_value(message("p", MeshMessageStatus::WaitingPermission)).unwrap();
    assert_eq!(value["promptId"], "p");
    assert_eq!(value["status"], "waiting_permission");
    assert!(value.get("reply").is_none());
}
