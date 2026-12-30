use super::*;

fn card(id: &str, session: &str) -> PopupCard {
    PopupCard {
        id: id.to_string(),
        session_id: session.to_string(),
        category: PopupCategory::Completed,
        kind: "turn_end".to_string(),
        title: "done".to_string(),
        body: None,
        timestamp: 1,
        duration_ms: None,
        input_placeholder: None,
    }
}

fn input(delivery: NotificationDelivery) -> DeliveryInput {
    DeliveryInput {
        delivery,
        only_when_unfocused: true,
        popup_eligible: true,
        session_scoped: true,
        attention: AttentionState::default(),
    }
}

#[test]
fn classify_only_three_deterministic_categories() {
    assert_eq!(
        classify_popup_category("turn_end", None),
        Some(PopupCategory::Completed)
    );
    assert_eq!(
        classify_popup_category("task_completed", None),
        Some(PopupCategory::Completed)
    );
    assert_eq!(
        classify_popup_category("error", None),
        Some(PopupCategory::Failed)
    );
    assert_eq!(
        classify_popup_category("waiting_input", None),
        Some(PopupCategory::Waiting)
    );
    assert_eq!(
        classify_popup_category("custom", Some(true)),
        Some(PopupCategory::Waiting)
    );
    assert_eq!(classify_popup_category("session_exited", None), None);
    assert_eq!(classify_popup_category("slow_tool", None), None);
    assert_eq!(classify_popup_category("agent_chat_error", None), None);
}

#[test]
fn not_watching_popup_mode_shows_card_only() {
    let plan = plan_delivery(input(NotificationDelivery::Popup)).expect("delivered");
    assert_eq!(
        plan,
        DeliveryPlan {
            system: false,
            popup: true
        }
    );
}

#[test]
fn main_focused_but_other_tab_still_pops() {
    let mut value = input(NotificationDelivery::Popup);
    value.attention = AttentionState {
        main_focused: true,
        session_watched: false,
    };
    assert_eq!(
        plan_delivery(value),
        Some(DeliveryPlan {
            system: false,
            popup: true
        })
    );
}

#[test]
fn watching_session_skips_everything() {
    let mut value = input(NotificationDelivery::Both);
    value.attention = AttentionState {
        main_focused: true,
        session_watched: true,
    };
    assert_eq!(plan_delivery(value), None);
}

#[test]
fn watching_with_only_unfocused_off_falls_back_to_system() {
    let mut value = input(NotificationDelivery::Popup);
    value.only_when_unfocused = false;
    value.attention = AttentionState {
        main_focused: true,
        session_watched: true,
    };
    assert_eq!(
        plan_delivery(value),
        Some(DeliveryPlan {
            system: true,
            popup: false
        })
    );
}

#[test]
fn system_and_both_modes() {
    assert_eq!(
        plan_delivery(input(NotificationDelivery::System)),
        Some(DeliveryPlan {
            system: true,
            popup: false
        })
    );
    assert_eq!(
        plan_delivery(input(NotificationDelivery::Both)),
        Some(DeliveryPlan {
            system: true,
            popup: true
        })
    );
}

#[test]
fn ineligible_notification_keeps_system_channel() {
    let mut value = input(NotificationDelivery::Popup);
    value.popup_eligible = false;
    assert_eq!(
        plan_delivery(value),
        Some(DeliveryPlan {
            system: true,
            popup: false
        })
    );
}

#[test]
fn non_session_scope_uses_main_focus() {
    let mut value = input(NotificationDelivery::Popup);
    value.session_scoped = false;
    value.popup_eligible = false;
    value.attention = AttentionState {
        main_focused: true,
        session_watched: false,
    };
    assert_eq!(plan_delivery(value), None);
    value.attention.main_focused = false;
    assert!(plan_delivery(value).is_some());
}

#[test]
fn same_session_keeps_only_latest_card() {
    let service = NotifyPopupService::new();
    assert!(service.upsert(card("a", "s1")).is_empty());
    assert!(service.upsert(card("b", "s2")).is_empty());
    assert_eq!(service.upsert(card("c", "s1")), vec!["a".to_string()]);
    let ids: Vec<String> = service.cards().into_iter().map(|c| c.id).collect();
    assert_eq!(ids, vec!["c", "b"]);
}

#[test]
fn queue_is_capped() {
    let service = NotifyPopupService::new();
    for i in 0..(MAX_CARDS + 5) {
        service.upsert(card(&format!("id{i}"), &format!("s{i}")));
    }
    assert_eq!(service.cards().len(), MAX_CARDS);
    assert_eq!(service.cards()[0].id, format!("id{}", MAX_CARDS + 4));
}

#[test]
fn dismiss_and_dismiss_sessions() {
    let service = NotifyPopupService::new();
    service.upsert(card("a", "s1"));
    service.upsert(card("b", "s2"));
    assert!(service.dismiss("a"));
    assert!(!service.dismiss("a"));
    assert_eq!(
        service.dismiss_sessions(&["s2".to_string()]),
        vec!["b".to_string()]
    );
    assert!(service.is_empty());
}

#[test]
fn watch_lookup_by_window() {
    let service = NotifyPopupService::new();
    service.upsert(card("a", "s1"));
    service.upsert(card("b", "s2"));
    service.set_watch(vec![
        WatchEntry {
            session_id: "s1".into(),
            window_label: "main".into(),
        },
        WatchEntry {
            session_id: "s2".into(),
            window_label: "popup-t2".into(),
        },
        WatchEntry {
            session_id: "s3".into(),
            window_label: "main".into(),
        },
    ]);
    assert_eq!(
        service.carded_sessions_visible_in("main"),
        vec!["s1".to_string()]
    );
    assert_eq!(
        service.carded_sessions_visible_in("popup-t2"),
        vec!["s2".to_string()]
    );
    assert_eq!(service.watching_windows("s2"), vec!["popup-t2".to_string()]);
    assert!(service.watching_windows("s9").is_empty());
}

#[test]
fn turn_clock_restarts_on_new_turn_and_survives_waiting() {
    let mut clock = TurnClock::default();
    let t0 = Instant::now();
    clock.on_transition("s", false, true, t0);
    let t1 = t0 + Duration::from_secs(5);
    // 等待输入后继续：同一轮，不重置
    clock.on_transition("s", true, true, t1);
    assert_eq!(clock.elapsed("s", t1), Some(Duration::from_secs(5)));
    // 非忙碌跃迁不动表
    clock.on_transition("s", false, false, t1);
    assert_eq!(clock.elapsed("s", t1), Some(Duration::from_secs(5)));
    // Idle 后新一轮：重置
    clock.on_transition("s", false, true, t1);
    assert_eq!(clock.elapsed("s", t1), Some(Duration::ZERO));
    assert_eq!(clock.elapsed("other", t1), None);
}

#[test]
fn pending_pop_out_roundtrip() {
    let service = NotifyPopupService::new();
    service.push_pending_pop_out(card("a", "s1"));
    service.push_pending_pop_out(card("b", "s1"));
    assert!(service.take_pending_pop_out("a").is_none());
    assert_eq!(
        service.take_pending_pop_out("b").map(|c| c.id),
        Some("b".to_string())
    );
    assert!(service.take_pending_pop_out("b").is_none());
}

#[test]
fn clear_drops_cards_and_pending_pop_outs() {
    let service = NotifyPopupService::new();
    service.upsert(card("a", "s1"));
    service.push_pending_pop_out(card("b", "s2"));
    service.clear();
    assert!(service.is_empty());
    assert!(service.take_pending_pop_out("b").is_none());
}
