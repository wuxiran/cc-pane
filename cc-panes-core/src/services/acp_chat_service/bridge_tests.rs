use super::*;

#[test]
fn idle_mobile_chats_are_reclaimable_only_when_unwatched_and_quiet() {
    let idle = MOBILE_CHAT_IDLE;
    let now = 10 * 60 * 60 * 1000;
    let old = Some(now - idle.as_millis() as i64);
    let fresh = Some(now - 1000);
    let ready = AcpChatPhase::Ready;
    assert!(mobile_chat_reclaimable(
        "mobile-1", ready, 0, old, now, idle
    ));
    assert!(!mobile_chat_reclaimable(
        "mobile-1", ready, 0, fresh, now, idle
    ));
    assert!(
        !mobile_chat_reclaimable("mobile-1", ready, 1, old, now, idle),
        "someone is watching"
    );
    assert!(!mobile_chat_reclaimable(
        "mobile-1",
        AcpChatPhase::Generating,
        0,
        old,
        now,
        idle
    ));
    assert!(
        !mobile_chat_reclaimable("tab-1", ready, 0, old, now, idle),
        "desktop chats untouched"
    );
    assert!(!mobile_chat_reclaimable("bot-a", ready, 0, old, now, idle));
    assert!(!mobile_chat_reclaimable(
        "mobile-1", ready, 0, None, now, idle
    ));
    assert!(mobile_chat_reclaimable(
        "mobile-1",
        AcpChatPhase::Exited,
        0,
        old,
        now,
        idle
    ));
}

#[test]
fn origin_follows_chat_id_prefix() {
    assert_eq!(ChatOrigin::for_chat_id("mobile-1"), ChatOrigin::Mobile);
    assert_eq!(ChatOrigin::for_chat_id("bot-alice"), ChatOrigin::Bot);
    assert_eq!(ChatOrigin::for_chat_id("tab-1"), ChatOrigin::Desktop);
}
