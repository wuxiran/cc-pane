use super::*;

#[test]
fn first_prompt_puts_context_before_instruction() {
    let body = first_prompt_body(Some("<handoff_context>x</handoff_context>"), "继续", "p1");
    assert_eq!(
        body["blocks"][0]["text"],
        "<handoff_context>x</handoff_context>"
    );
    assert_eq!(body["blocks"][1]["text"], "继续");
    assert_eq!(body["promptId"], "p1");
    let bare = first_prompt_body(None, "hi", "p2");
    assert_eq!(bare["blocks"].as_array().unwrap().len(), 1);
}

#[test]
fn prompt_ids_are_unique_and_prefixed() {
    let (a, b) = (prompt_id(), prompt_id());
    assert!(a.starts_with("handoff-") && a.len() == "handoff-".len() + 24);
    assert_ne!(a, b);
    assert!(is_safe_segment(&a));
}
