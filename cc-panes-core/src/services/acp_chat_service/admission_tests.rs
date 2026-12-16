use super::*;

#[test]
fn preamble_merges_into_first_text_block() {
    let mut blocks = vec![
        json!({"type": "image", "data": "x"}),
        json!({"type": "text", "text": "hi"}),
    ];
    prepend_preamble("P", &mut blocks);
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[1]["text"], "P\n\n---\n\nhi");
}

#[test]
fn preamble_gets_its_own_block_without_text() {
    let mut blocks = vec![json!({"type": "image", "data": "x"})];
    prepend_preamble("P", &mut blocks);
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0], json!({"type": "text", "text": "P"}));
}

#[test]
fn rejected_admission_puts_the_preamble_back() {
    let store = Arc::new(Preambles::default());
    store.set("c", Some("persona".into()));
    {
        let mut admission = Admission::new(store.clone(), "c", None, None);
        let mut blocks = vec![json!({"type": "text", "text": "hi"})];
        admission.apply(&mut blocks);
        assert!(blocks[0]["text"].as_str().unwrap().starts_with("persona"));
        assert!(store.peek("c").is_none());
        // dropped without commit: rejected
    }
    assert_eq!(store.peek("c").as_deref(), Some("persona"));
}

#[test]
fn committed_admission_consumes_the_preamble() {
    let store = Arc::new(Preambles::default());
    store.set("c", Some("persona".into()));
    let mut admission = Admission::new(store.clone(), "c", None, None);
    let mut blocks = vec![json!({"type": "text", "text": "hi"})];
    admission.apply(&mut blocks);
    admission.commit();
    assert!(store.peek("c").is_none());
}

#[test]
fn user_prompt_carries_the_original_blocks_before_the_announcement() {
    let store = Arc::new(Preambles::default());
    store.set("c", Some("persona".into()));
    let announce = PromptAnnouncement {
        kind: "external_prompt".into(),
        payload: json!({"promptId": "p"}),
    };
    let user = UserPrompt::new(Some("p".into()), "im");
    let mut admission = Admission::new(store, "c", Some(announce), Some(user));
    let mut blocks = vec![json!({"type": "text", "text": "hi"})];
    admission.apply(&mut blocks);
    let events = admission.take_events();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].kind, "user_prompt");
    assert_eq!(
        events[0].payload,
        json!({"promptId": "p", "blocks": [{"type": "text", "text": "hi"}], "origin": "im"})
    );
    assert_eq!(events[1].kind, "external_prompt");
    assert!(admission.take_events().is_empty());
}

#[test]
fn user_prompt_generates_an_id_when_missing() {
    let user = UserPrompt::new(Some("  ".into()), "mobile");
    assert!(!user.prompt_id.is_empty());
    assert_eq!(UserPrompt::new(Some("x".into()), "mobile").prompt_id, "x");
    assert_eq!(
        UserPrompt::new(Some("A-b ".into()), "mobile").prompt_id,
        "A-b ",
        "kept verbatim"
    );
}

#[test]
fn auto_approve_override_is_normalized_and_taken_once() {
    let store = Arc::new(Preambles::default());
    let mut admission = Admission::new(store.clone(), "c", None, None)
        .with_auto_approve_override(Some(vec![" read ".into(), "".into()]));
    assert_eq!(
        admission.take_auto_approve_override(),
        Some(vec!["read".into()])
    );
    assert_eq!(admission.take_auto_approve_override(), None);
    let mut deny =
        Admission::new(store, "c", None, None).with_auto_approve_override(Some(Vec::new()));
    assert_eq!(
        deny.take_auto_approve_override(),
        Some(Vec::new()),
        "an empty override (deny / ask) still replaces the session set"
    );
}

#[test]
fn restore_does_not_override_a_newer_preamble() {
    let store = Arc::new(Preambles::default());
    store.set("c", Some("old".into()));
    let mut admission = Admission::new(store.clone(), "c", None, None);
    admission.apply(&mut vec![json!({"type": "text", "text": "hi"})]);
    store.set("c", Some("new".into()));
    drop(admission);
    assert_eq!(store.peek("c").as_deref(), Some("new"));
}
