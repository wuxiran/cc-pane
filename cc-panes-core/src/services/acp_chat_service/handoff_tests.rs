use super::*;

fn item(id: &str, kind: &str, text: &str) -> Value {
    json!({"type": kind, "id": id, "at": 1, "text": text})
}

fn ids(items: &[Value]) -> Vec<String> {
    items
        .iter()
        .map(|item| item["id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn handoff_context_blocks_are_recognized() {
    assert!(is_handoff_context("  <handoff_context>\nThis conversation"));
    assert!(!is_handoff_context("Fix <handoff_context> later"));
}

#[test]
fn engine_trail_is_trimmed_deduped_and_bounded() {
    let trail = normalize_engine_trail(vec![
        "claude".into(),
        " claude ".into(),
        "".into(),
        "x".repeat(200),
        "codex".into(),
        "claude".into(),
    ]);
    assert_eq!(trail, ["claude", "codex", "claude"]);
    let long: Vec<String> = (0..40).map(|index| format!("e{index}")).collect();
    let bounded = normalize_engine_trail(long);
    assert_eq!(bounded.len(), MAX_ENGINE_TRAIL);
    assert_eq!(bounded.last().unwrap(), "e39");
}

#[test]
fn meta_tracks_engines_across_writes() {
    let dir = tempfile::tempdir().unwrap();
    let service = AcpChatService::new(dir.path().into());
    service.write_chat_meta("s1", "claude", "/repo", None);
    service.write_chat_meta("s1", "claude", "/repo", None);
    let history = service.list_chat_history();
    assert_eq!(history[0]["engines"], json!(["claude"]));
}

#[test]
fn handoff_save_replaces_inherited_and_records_engines() {
    let dir = tempfile::tempdir().unwrap();
    let service = AcpChatService::new(dir.path().into());
    service.write_chat_meta("s2", "codex", "/repo", None);
    let divider = json!({"type": "notice", "id": "h", "at": 2, "text": "handoff",
        "handoff": {"from": "Claude", "to": "Codex", "fromEngineId": "claude", "toEngineId": "codex"}});
    service
        .save_chat_transcript_with(
            "s2",
            Vec::new(),
            Some(vec![item("a", "user", "hi"), divider]),
            Some(vec!["claude".into(), "codex".into()]),
        )
        .unwrap();
    // 之后的普通保存只替换本会话正文，继承段（含交接分隔线）保留。
    service
        .save_chat_transcript("s2", vec![item("c", "user", "next")])
        .unwrap();
    let (flat, _) = transcript::load(dir.path(), "s2").unwrap();
    assert_eq!(ids(&flat), ["a", "h", "c"]);
    assert_eq!(flat[1]["handoff"]["toEngineId"], "codex");
    assert_eq!(
        service.list_chat_history()[0]["engines"],
        json!(["claude", "codex"])
    );

    let restore = transcript::inherited_restore(dir.path(), "s2").unwrap();
    assert_eq!(restore["inheritedOnly"], true);
    assert_eq!(restore["acpSessionId"], "s2");
    assert_eq!(ids(restore["items"].as_array().unwrap()), ["a", "h"]);
}

#[test]
fn inherited_restore_is_none_without_inherited_segment() {
    let dir = tempfile::tempdir().unwrap();
    transcript::save(dir.path(), "s1", vec![item("a", "user", "hi")]).unwrap();
    assert!(transcript::inherited_restore(dir.path(), "s1").is_none());
    assert!(transcript::inherited_restore(dir.path(), "missing").is_none());
}

#[test]
fn handoff_save_skips_sessions_without_meta() {
    let dir = tempfile::tempdir().unwrap();
    let service = AcpChatService::new(dir.path().into());
    service
        .save_chat_transcript_with(
            "orphan",
            Vec::new(),
            Some(vec![item("a", "user", "hi")]),
            Some(vec!["claude".into()]),
        )
        .unwrap();
    assert!(transcript::load(dir.path(), "orphan").is_none());
}
