use super::*;

#[test]
fn mark_then_is_marked_returns_flag() {
    let reg = TurnNotifyRegistry::new();
    reg.mark("s1", true);
    let mark = reg.is_marked("s1").expect("should be marked");
    assert!(mark.im_forwarded);
    // 查不删：再查仍在
    assert!(reg.is_marked("s1").is_some());
}

#[test]
fn im_forwarded_false_is_preserved() {
    let reg = TurnNotifyRegistry::new();
    reg.mark("s1", false);
    let mark = reg.is_marked("s1").expect("should be marked");
    assert!(!mark.im_forwarded);
}

#[test]
fn clear_removes_mark() {
    let reg = TurnNotifyRegistry::new();
    reg.mark("s1", true);
    reg.clear("s1");
    assert!(reg.is_marked("s1").is_none());
}

#[test]
fn unmarked_session_returns_none() {
    let reg = TurnNotifyRegistry::new();
    assert!(reg.is_marked("nope").is_none());
}

#[test]
fn remark_overwrites_flag() {
    let reg = TurnNotifyRegistry::new();
    reg.mark("s1", false);
    reg.mark("s1", true);
    assert!(reg.is_marked("s1").expect("marked").im_forwarded);
}

#[test]
fn expired_mark_treated_as_absent() {
    let reg = TurnNotifyRegistry::new();
    reg.marks.lock().unwrap().insert(
        "s1".to_string(),
        TurnMark {
            at: Instant::now() - MARK_TTL - Duration::from_secs(1),
            im_forwarded: true,
        },
    );
    assert!(reg.is_marked("s1").is_none());
    // 过期条目已被顺手移除
    assert!(reg.marks.lock().unwrap().is_empty());
}
