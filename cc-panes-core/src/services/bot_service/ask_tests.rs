use super::*;

#[test]
fn ask_ids_are_bounded_and_safe() {
    assert!(valid_ask_id("ask-1_a"));
    assert!(!valid_ask_id(""));
    assert!(!valid_ask_id("a b"));
    assert!(!valid_ask_id(&"x".repeat(ASK_ID_MAX + 1)));
}

#[test]
fn registry_cancels_only_inflight_and_unregisters_on_drop() {
    let registry = BotAskRegistry::default();
    assert!(!registry.cancel("a1"));
    {
        let (_slot, rx) = registry.register("a1").unwrap();
        assert!(registry.register("a1").is_err(), "duplicate ids rejected");
        assert!(!*rx.borrow());
        assert!(registry.cancel("a1"));
        assert!(*rx.borrow());
        assert_eq!(registry.len(), 1);
    }
    assert_eq!(registry.len(), 0);
    assert!(!registry.cancel("a1"));
}

#[tokio::test]
async fn cancelled_waits_for_signal_and_ignores_missing_source() {
    let (tx, rx) = watch::channel(false);
    let mut cancel: CancelRx = Some(rx);
    assert!(!is_cancelled(&cancel));
    let pending = tokio::time::timeout(Duration::from_millis(20), cancelled(&mut cancel)).await;
    assert!(pending.is_err(), "no signal yet");
    tx.send_replace(true);
    tokio::time::timeout(Duration::from_secs(1), cancelled(&mut cancel))
        .await
        .expect("signal wakes the waiter");
    assert!(is_cancelled(&cancel));

    let mut none: CancelRx = None;
    let idle = tokio::time::timeout(Duration::from_millis(20), cancelled(&mut none)).await;
    assert!(idle.is_err(), "IM path never cancels");

    let (tx, rx) = watch::channel(false);
    drop(tx);
    let mut orphan: CancelRx = Some(rx);
    let idle = tokio::time::timeout(Duration::from_millis(20), cancelled(&mut orphan)).await;
    assert!(idle.is_err(), "dropped sender is not a cancel");
}

#[test]
fn tap_detects_own_announcement() {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut tap = TurnTap {
        events: rx,
        seen: Vec::new(),
    };
    assert!(!tap.admitted("bot-a", "p1"));
    let announce = |prompt_id: &str| AcpChatEvent {
        chat_id: "bot-a".into(),
        kind: EXTERNAL_PROMPT_EVENT_KIND.into(),
        payload: json!({"promptId": prompt_id}),
    };
    tx.send(announce("p0")).unwrap();
    assert!(!tap.admitted("bot-a", "p1"), "someone else's turn");
    tx.send(announce("p1")).unwrap();
    assert!(tap.admitted("bot-a", "p1"));
    assert_eq!(tap.seen.len(), 2);
}
