use super::*;

#[test]
fn clamp_truncates_text_and_caps_lists() {
    let mut tag = PlanTag {
        intent: Some("x".repeat(500)),
        followups: Some("y".repeat(800)),
        tags: (0..20).map(|i| format!("tag{}", i)).collect(),
        scope: (0..20).map(|i| format!("scope{}", i)).collect(),
        ..Default::default()
    };
    tag.clamp();
    assert_eq!(tag.intent.unwrap().chars().count(), INTENT_MAX_CHARS);
    assert_eq!(tag.followups.unwrap().chars().count(), FOLLOWUPS_MAX_CHARS);
    assert_eq!(tag.tags.len(), TAG_MAX_ITEMS);
    assert_eq!(tag.scope.len(), SCOPE_MAX_ITEMS);

    // 单项超长截断
    let mut tag = PlanTag {
        tags: vec!["x".repeat(200)],
        scope: vec!["y".repeat(200)],
        ..Default::default()
    };
    tag.clamp();
    assert_eq!(tag.tags[0].chars().count(), TAG_ITEM_MAX_CHARS);
    assert_eq!(tag.scope[0].chars().count(), SCOPE_ITEM_MAX_CHARS);
}

#[test]
fn clamp_normalizes_risk() {
    // 未知 risk 丢弃；大小写与空白归一
    for (input, expected) in [("extreme", None), ("  HIGH  ", Some("high"))] {
        let mut tag = PlanTag {
            risk: Some(input.to_string()),
            ..Default::default()
        };
        tag.clamp();
        assert_eq!(tag.risk.as_deref(), expected, "input: {input:?}");
    }
}
