use super::*;
use serde_json::json;

fn request() -> UndoAcpFileEdit {
    UndoAcpFileEdit {
        acp_session_id: "session".into(),
        tool_call_id: "tool".into(),
        path: "file".into(),
        old_text: OriginalText::Text("before".into()),
        new_text: "after".into(),
    }
}
fn update(status: &str) -> Value {
    json!({"update":{"sessionUpdate":"tool_call","toolCallId":"tool","status":status,"content":[{"type":"diff","path":"file","oldText":"before","newText":"after"}]}})
}

#[test]
fn requires_observed_completed_matching_content_and_disallows_duplicate_undo() {
    let mut edits = ObservedEdits::default();
    for status in ["pending", "in_progress", "failed"] {
        edits.remember(&update(status));
        assert!(edits.matching_edit(&request()).is_none());
    }
    edits.remember(&update("completed"));
    let mut wrong = request();
    wrong.old_text = OriginalText::Text("invented".into());
    assert!(edits.matching_edit(&wrong).is_none());
    edits.matching_edit(&request()).unwrap().undone = true;
    edits.remember(&update("completed"));
    assert!(edits.matching_edit(&request()).is_none());
}

#[test]
fn merges_status_updates_but_rejects_missing_original_and_duplicate_paths() {
    let mut edits = ObservedEdits::default();
    edits.remember(&update("in_progress"));
    edits.remember(&json!({"update":{"sessionUpdate":"tool_call_update","toolCallId":"tool","status":"completed"}}));
    assert!(edits.matching_edit(&request()).is_some());
    let mut invalid = update("completed");
    invalid["update"]["content"][0]
        .as_object_mut()
        .unwrap()
        .remove("oldText");
    edits.remember(&invalid);
    assert!(edits.matching_edit(&request()).is_none());
    let mut duplicate = update("completed");
    let block = duplicate["update"]["content"][0].clone();
    duplicate["update"]["content"]
        .as_array_mut()
        .unwrap()
        .push(block);
    edits.remember(&duplicate);
    assert!(edits.matching_edit(&request()).is_none());
}

#[test]
fn bounds_retained_tool_calls() {
    let mut edits = ObservedEdits::default();
    edits.remember(&update("completed"));
    for id in 0..MAX_CALLS {
        edits
            .remember(&json!({"update":{"sessionUpdate":"tool_call","toolCallId":id.to_string()}}));
    }
    assert_eq!(edits.0.len(), MAX_CALLS);
    assert!(edits.matching_edit(&request()).is_none());
}

#[test]
fn accepts_explicit_new_file_but_not_missing_original_or_forged_empty_original() {
    let mut edits = ObservedEdits::default();
    let mut created = update("completed");
    created["update"]["content"][0]["oldText"] = Value::Null;
    edits.remember(&created);
    let mut request = request();
    request.old_text = OriginalText::Absent(());
    assert!(edits.matching_edit(&request).is_some());
    request.old_text = OriginalText::Text(String::new());
    assert!(edits.matching_edit(&request).is_none());
    created["update"]["content"][0]
        .as_object_mut()
        .unwrap()
        .remove("oldText");
    edits.remember(&created);
    request.old_text = OriginalText::Absent(());
    assert!(edits.matching_edit(&request).is_none());
    let mut wire = json!({"acpSessionId":"session","toolCallId":"tool","path":"file","oldText":null,"newText":"after"});
    assert!(serde_json::from_value::<UndoAcpFileEdit>(wire.clone()).is_ok());
    wire.as_object_mut().unwrap().remove("oldText");
    assert!(serde_json::from_value::<UndoAcpFileEdit>(wire).is_err());
}
