use super::*;

#[test]
fn context_prompt_locks_readonly_and_result_shape() {
    let prompt = build_context_prompt("Who owns pane state?");
    assert!(prompt.contains(CCE_RESULT_MARKER));
    assert!(prompt.contains("Do not modify, create, or delete files"));
    assert!(prompt.contains("Who owns pane state?"));
}

#[test]
fn do_prompt_includes_allowed_paths_and_readonly() {
    let prompt = build_do_prompt("fix the bug", true, &["web/stores".into()]);
    assert!(prompt.contains("Read-only turn"));
    assert!(prompt.contains("web/stores"));
    assert!(prompt.contains("fix the bug"));
    assert!(prompt.contains("Do not push to a remote"));
}

#[test]
fn normalize_drops_preamble() {
    let raw = "Sure, I looked around.\n\nCCE_SEARCH_RESULT\nintent: pane state\ngaps: none";
    let normalized = normalize_cce_search_result(raw);
    assert!(normalized.starts_with(CCE_RESULT_MARKER));
    assert!(!normalized.contains("Sure, I looked"));
}
