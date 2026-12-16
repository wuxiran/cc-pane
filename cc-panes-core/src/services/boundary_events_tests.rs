use super::*;

#[test]
fn event_names_are_unique() {
    let mut names: Vec<&str> = BOUNDARY_EVENTS.iter().map(|e| e.name).collect();
    names.sort_unstable();
    let before = names.len();
    names.dedup();
    assert_eq!(before, names.len(), "契约表里有重名事件");
}

#[test]
fn every_event_documents_legacy_behavior_and_rationale() {
    // 空文案等于没写：后来者看到表却不知道为什么，照样会「看着能改」就改。
    for event in BOUNDARY_EVENTS {
        assert!(
            !event.legacy_app_behavior.trim().is_empty(),
            "{} 缺旧版兼容说明",
            event.name
        );
        assert!(
            !event.rationale.trim().is_empty(),
            "{} 缺语义说明",
            event.name
        );
    }
}

#[test]
fn droppable_events_are_the_exception() {
    // 只有 output 可丢。任何新增的可丢事件都该在这里被人看见并复核——
    // 「丢了没人知道」正是 docs/45 那类事故的形态。
    let droppable: Vec<&str> = BOUNDARY_EVENTS
        .iter()
        .filter(|e| e.loss == LossSemantics::DroppableWithDesync)
        .map(|e| e.name)
        .collect();
    assert_eq!(droppable, vec![crate::constants::events::TERMINAL_OUTPUT]);
}

#[test]
fn inbound_messages_are_unique_and_documented() {
    let mut names: Vec<&str> = INBOUND_CONTROL_MESSAGES.iter().map(|m| m.name).collect();
    names.sort_unstable();
    let before = names.len();
    names.dedup();
    assert_eq!(before, names.len(), "入站契约表里有重名消息");
    for message in INBOUND_CONTROL_MESSAGES {
        assert!(
            matches!(message.channel, "control-ws" | "rest"),
            "{} 的 channel 必须是 control-ws 或 rest，实为 {}",
            message.name,
            message.channel
        );
        assert!(
            !message.daemon_handler.trim().is_empty(),
            "{} 缺 daemon 侧 handler 说明",
            message.name
        );
        assert!(
            !message.app_sender.trim().is_empty(),
            "{} 缺 app 侧发送点说明",
            message.name
        );
        assert!(
            !message.rationale.trim().is_empty(),
            "{} 缺语义说明",
            message.name
        );
    }
}

#[test]
fn is_boundary_event_matches_table() {
    assert!(is_boundary_event(crate::constants::events::TERMINAL_OUTPUT));
    assert!(is_boundary_event("notifier"));
    assert!(!is_boundary_event(
        crate::constants::events::TERMINAL_STATUS
    ));
}
