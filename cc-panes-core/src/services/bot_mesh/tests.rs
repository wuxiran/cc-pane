use super::*;

fn active(prompt: &str, hops: u32) -> ActiveTrace {
    ActiveTrace {
        prompt_id: prompt.into(),
        trace_id: format!("tr-{prompt}"),
        hops,
        relay: None,
    }
}

#[test]
fn active_traces_are_cleared_only_by_their_own_prompt() {
    let traces = ActiveTraces::default();
    traces.set("bot", active("p1", 1));
    // p1 的回合结束得晚、p2 已被接纳：p1 的清除不能抹掉 p2。
    traces.set("bot", active("p2", 2));
    traces.clear("bot", "p1");
    assert_eq!(traces.get("bot").unwrap().prompt_id, "p2");
    traces.clear("bot", "p2");
    assert!(traces.get("bot").is_none());
}

#[test]
fn persona_summary_takes_first_meaningful_line() {
    assert_eq!(persona_summary("\n\n# Reviewer\nmore"), "Reviewer");
    assert_eq!(persona_summary(""), "");
    let long = "x".repeat(200);
    assert_eq!(
        persona_summary(&long).chars().count(),
        PERSONA_SUMMARY_MAX + 1
    );
}

#[test]
fn status_label_maps_phases() {
    assert_eq!(status_label(None), "idle");
    assert_eq!(
        status_label(Some(crate::services::AcpChatPhase::Generating)),
        "generating"
    );
}

#[test]
fn bot_list_accepts_array_or_object() {
    let array = json!([{"id": "a", "name": "A", "remotePolicy": "full"}, {"name": "no id"}]);
    let parsed = parse_bot_list(&array);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].chat_id, "bot-a");
    assert_eq!(parsed[0].remote_policy, RemotePolicy::Full);
    assert_eq!(parsed[0].status, "idle");
    let object = json!({"bots": [{"id": "b", "remotePolicy": "weird"}]});
    let parsed = parse_bot_list(&object);
    assert_eq!(parsed[0].remote_policy, RemotePolicy::AskOrigin);
}

#[test]
fn shared_bot_serializes_contract_fields() {
    let bot: Bot = serde_json::from_value(
        json!({"id": "b1", "name": "Rev", "engineId": "claude", "persona": "Reviews PRs"}),
    )
    .unwrap();
    assert!(bot.remote_shared, "bots are shared by default");
    let value = serde_json::to_value(shared_bot(&bot, "idle".into())).unwrap();
    for key in [
        "id",
        "name",
        "avatar",
        "engineId",
        "personaSummary",
        "status",
        "remotePolicy",
        "chatId",
    ] {
        assert!(value.get(key).is_some(), "{key}");
    }
    assert_eq!(value["remotePolicy"], "ask_origin");
    assert!(value.get("persona").is_none(), "full persona stays private");
}
