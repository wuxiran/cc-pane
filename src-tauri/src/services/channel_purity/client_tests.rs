use super::*;

#[test]
fn endpoint_url_adds_v1_only_when_missing() {
    assert_eq!(
        endpoint_url("https://a.test", "/messages"),
        "https://a.test/v1/messages"
    );
    assert_eq!(
        endpoint_url("https://a.test/", "/messages"),
        "https://a.test/v1/messages"
    );
    assert_eq!(
        endpoint_url("https://a.test/v1", "/responses"),
        "https://a.test/v1/responses"
    );
    assert_eq!(
        endpoint_url("https://a.test/api/v3/", "/chat/completions"),
        "https://a.test/api/v3/chat/completions"
    );
    assert_eq!(
        endpoint_url("https://a.test/vendor", "/models"),
        "https://a.test/vendor/v1/models"
    );
}

#[test]
fn reply_text_for_each_protocol() {
    let anthropic = ProbeReply {
        status: 200,
        body: json!({"content": [{"type": "thinking", "thinking": "x"}, {"type": "text", "text": "hi"}]}),
        error_text: None,
    };
    assert_eq!(anthropic.text(Protocol::Anthropic), "hi");
    let responses = ProbeReply {
        status: 200,
        body: json!({"output": [{"type": "reasoning"}, {"type": "message", "content": [{"type": "output_text", "text": "yo"}]}]}),
        error_text: None,
    };
    assert_eq!(responses.text(Protocol::Responses), "yo");
    let chat = ProbeReply {
        status: 200,
        body: json!({"choices": [{"message": {"content": "hey"}}]}),
        error_text: None,
    };
    assert_eq!(chat.text(Protocol::Chat), "hey");
}

#[test]
fn scrub_removes_echoed_key() {
    assert_eq!(scrub("bad key sk-abcdef123", "sk-abcdef123"), "bad key ***");
    assert_eq!(scrub("no key", "sk-abcdef123"), "no key");
}
