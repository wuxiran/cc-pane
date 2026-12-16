use super::*;
use serde_json::json;

fn event(chat_id: &str, n: usize) -> AcpChatEvent {
    AcpChatEvent {
        chat_id: chat_id.into(),
        kind: "update".into(),
        payload: json!({"n": n}),
    }
}

#[test]
fn long_turns_and_noisy_neighbours_lose_nothing() {
    let tap = EventTap::default();
    let mut mine = tap.subscribe("bot-a");
    // 远超旧 broadcast 容量（2048），且夹杂别的会话的流量。
    for n in 0..10_000 {
        tap.send(&event("other", n));
        tap.send(&event("bot-a", n));
    }
    let mut received = 0;
    while let Ok(event) = mine.try_recv() {
        assert_eq!(event.chat_id, "bot-a");
        assert_eq!(event.payload["n"], received);
        received += 1;
    }
    assert_eq!(received, 10_000);
}

#[test]
fn dropped_subscribers_are_pruned() {
    let tap = EventTap::default();
    let first = tap.subscribe("c");
    let _second = tap.subscribe("c");
    drop(first);
    tap.send(&event("c", 0));
    assert_eq!(tap.subscriber_count("c"), 1);
    drop(_second);
    tap.send(&event("c", 1));
    assert_eq!(tap.subscriber_count("c"), 0);
}

#[test]
fn every_send_lands_in_the_ring_even_without_subscribers() {
    let tap = EventTap::default();
    assert!(tap.send(&event("bot-a", 0)));
    assert!(tap.send(&event("bot-a", 1)));
    assert_eq!(tap.hub().info("bot-a").unwrap().last_seq, 2);
    let prompt = AcpChatEvent {
        chat_id: "bot-a".into(),
        kind: "user_prompt".into(),
        payload: json!({"promptId": "p", "origin": "im"}),
    };
    let mut sub = tap.subscribe("bot-a");
    assert!(tap.send(&prompt));
    assert!(!tap.send(&prompt), "duplicate promptId is dropped");
    assert_eq!(sub.try_recv().unwrap().kind, "user_prompt");
    assert!(sub.try_recv().is_err());
}
