use super::*;
use serde_json::json;

const KEY: &str = "sk-ant-api03-AbCdEf0123456789abcdefGHIJ";

fn run(value: serde_json::Value) -> (BodyOutcome, Vec<RedactionHit>) {
    let redactor = Redactor::new([3; 32]);
    let mut hits = Vec::new();
    let bytes = serde_json::to_vec(&value).unwrap();
    (redact_request_body(&bytes, &redactor, &mut hits), hits)
}

fn changed(outcome: BodyOutcome) -> serde_json::Value {
    match outcome {
        BodyOutcome::Changed(bytes) => serde_json::from_slice(&bytes).unwrap(),
        other => panic!("expected change, got {other:?}"),
    }
}

#[test]
fn anthropic_text_and_tool_results_are_redacted_but_thinking_is_untouched() {
    let thinking =
        json!({"type": "thinking", "thinking": format!("saw {KEY}"), "signature": "sig=="});
    let redacted_thinking = json!({"type": "redacted_thinking", "data": format!("{KEY}")});
    let body = json!({
        "model": "claude",
        "system": [{"type": "text", "text": format!("sys {KEY}"), "cache_control": {"type": "ephemeral"}}],
        "messages": [
            {"role": "user", "content": format!("hi {KEY}")},
            {"role": "assistant", "content": [
                thinking.clone(),
                redacted_thinking.clone(),
                {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": format!("echo {KEY}")}}
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": format!("out {KEY}")}]},
                {"type": "tool_result", "tool_use_id": "t2", "content": format!("plain {KEY}")}
            ]}
        ]
    });
    let (outcome, hits) = run(body.clone());
    assert_eq!(hits.len(), 5);
    let out = changed(outcome);
    let text = out.to_string();
    // 只有 thinking 两块里还留着原文。
    assert_eq!(out["messages"][1]["content"][0], thinking);
    assert_eq!(out["messages"][1]["content"][1], redacted_thinking);
    assert_eq!(text.matches(KEY).count(), 2);
    assert!(out["system"][0]["text"]
        .as_str()
        .unwrap()
        .starts_with("sys [REDACTED:anthropic_key:"));
    assert_eq!(
        out["system"][0]["cache_control"],
        json!({"type": "ephemeral"})
    );
}

#[test]
fn json_structure_and_key_order_are_preserved() {
    let raw = format!(
        r#"{{"z":1,"model":"m","messages":[{{"role":"user","content":"k {KEY}"}}],"a":{{"y":2.5,"b":[true,null]}},"stream":true}}"#
    );
    let redactor = Redactor::new([3; 32]);
    let mut hits = Vec::new();
    let BodyOutcome::Changed(out) = redact_request_body(raw.as_bytes(), &redactor, &mut hits)
    else {
        panic!("expected change");
    };
    let out = String::from_utf8(out).unwrap();
    let placeholder = &hits[0];
    let expected = raw.replace(
        KEY,
        &format!(
            "[REDACTED:{}:{}]",
            placeholder.kind, placeholder.fingerprint
        ),
    );
    assert_eq!(out, expected);
}

#[test]
fn same_body_redacts_to_identical_bytes() {
    let body = json!({"messages": [{"role": "user", "content": format!("{KEY} and {KEY}")}]});
    let (first, _) = run(body.clone());
    let (second, _) = run(body);
    assert_eq!(first, second);
}

#[test]
fn openai_responses_and_chat_fields_are_covered() {
    let body = json!({
        "instructions": format!("i {KEY}"),
        "input": [
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": format!("u {KEY}")}]},
            {"type": "reasoning", "encrypted_content": format!("{KEY}"), "summary": []},
            {"type": "function_call", "call_id": "c", "name": "shell", "arguments": format!("{{\"cmd\":\"echo {KEY}\"}}")},
            {"type": "function_call_output", "call_id": "c", "output": format!("o {KEY}")}
        ]
    });
    let (outcome, hits) = run(body);
    assert_eq!(hits.len(), 4);
    let out = changed(outcome);
    assert_eq!(out["input"][1]["encrypted_content"], json!(KEY));
    let args: serde_json::Value =
        serde_json::from_str(out["input"][2]["arguments"].as_str().unwrap()).unwrap();
    assert!(args["cmd"].as_str().unwrap().contains("[REDACTED:"));

    let chat = json!({"messages": [
        {"role": "assistant", "content": null, "tool_calls": [{"id": "x", "type": "function", "function": {"name": "f", "arguments": format!("{{\"k\":\"{KEY}\"}}")}}]},
        {"role": "tool", "tool_call_id": "x", "content": format!("r {KEY}")}
    ]});
    let (outcome, hits) = run(chat);
    assert_eq!(hits.len(), 2);
    assert!(!changed(outcome).to_string().contains(KEY));
}

#[test]
fn unknown_blocks_are_scanned_but_blacklisted_payloads_are_not() {
    let b64 = format!("{KEY}AAAA");
    let body = json!({"messages": [{"role": "user", "content": [
        {"type": "future_block", "note": format!("n {KEY}"), "nested": {"deep": [format!("d {KEY}")]}},
        {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": b64.clone()}},
        {"type": "document", "source": {"type": "base64", "media_type": "application/pdf", "data": b64.clone()}},
        {"type": "document", "source": {"type": "text", "media_type": "text/plain", "data": format!("t {KEY}")}},
        {"type": "web_search_tool_result", "content": [{"type": "web_search_result", "title": format!("w {KEY}"), "encrypted_content": b64.clone()}]},
        {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{b64}")}},
        {"type": "text", "text": format!("x {KEY}"), "signature": b64.clone()}
    ]}]});
    let (outcome, hits) = run(body);
    assert_eq!(hits.len(), 5, "{hits:?}");
    let out = changed(outcome);
    let blocks = &out["messages"][0]["content"];
    assert!(!blocks[0].to_string().contains(KEY));
    assert_eq!(blocks[1]["source"]["data"], json!(b64));
    assert_eq!(blocks[2]["source"]["data"], json!(b64));
    assert!(!blocks[3].to_string().contains(KEY));
    assert_eq!(blocks[4]["content"][0]["encrypted_content"], json!(b64));
    assert!(!blocks[4]["content"][0]["title"].to_string().contains(KEY));
    assert!(blocks[5]["image_url"]["url"]
        .as_str()
        .unwrap()
        .contains(KEY));
    assert_eq!(blocks[6]["signature"], json!(b64));
}

#[test]
fn json_arguments_are_parsed_before_scanning() {
    // `.env` 内容经 JSON 转义成 `\n`，整串扫时行首锚点失效；解析后才认得出来。
    let args = json!({"path": ".env", "content": "A=1\nDB_PASSWORD=hunter2pass\n"}).to_string();
    let body = json!({"input": [
        {"type": "function_call", "call_id": "c", "name": "write", "arguments": args.clone()},
        {"type": "function_call", "call_id": "d", "name": "raw", "arguments": format!("not json {KEY}")},
        {"type": "function_call", "call_id": "e", "name": "clean", "arguments": "{ \"a\" : 1 }"}
    ]});
    let (outcome, hits) = run(body);
    assert_eq!(hits.len(), 2, "{hits:?}");
    let out = changed(outcome);
    let parsed: serde_json::Value =
        serde_json::from_str(out["input"][0]["arguments"].as_str().unwrap()).unwrap();
    let content = parsed["content"].as_str().unwrap();
    assert!(
        content.starts_with("A=1\nDB_PASSWORD=[REDACTED:env_secret:"),
        "{content}"
    );
    assert!(!out["input"][1]["arguments"].as_str().unwrap().contains(KEY));
    // 没命中的参数一个字节都不动（含原有空格）。
    assert_eq!(out["input"][2]["arguments"], json!("{ \"a\" : 1 }"));
}

#[test]
fn unknown_response_items_are_scanned_and_reasoning_is_not() {
    let body = json!({"input": [
        {"type": "reasoning", "summary": [{"type": "summary_text", "text": format!("{KEY}")}], "encrypted_content": "x"},
        {"type": "compaction", "encrypted_content": format!("{KEY}")},
        {"type": "web_search_call", "action": {"query": format!("q {KEY}")}, "id": "ws_1"}
    ]});
    let (outcome, hits) = run(body);
    assert_eq!(hits.len(), 1);
    let out = changed(outcome);
    assert_eq!(out["input"][0]["summary"][0]["text"], json!(KEY));
    assert_eq!(out["input"][1]["encrypted_content"], json!(KEY));
    assert!(!out["input"][2].to_string().contains(KEY));
}

#[test]
fn unrecognized_and_clean_bodies_pass_through() {
    let redactor = Redactor::new([3; 32]);
    let mut hits = Vec::new();
    assert_eq!(
        redact_request_body(b"not json", &redactor, &mut hits),
        BodyOutcome::NotJson
    );
    assert!(matches!(
        redact_request_body(
            br#"{"foo": "sk-ant-api03-AbCdEf0123456789abcdefGHIJ"}"#,
            &redactor,
            &mut hits
        ),
        BodyOutcome::Unrecognized(_)
    ));
    assert_eq!(
        redact_request_body(
            br#"{"messages":[{"role":"user","content":"hi"}]}"#,
            &redactor,
            &mut hits
        ),
        BodyOutcome::Unchanged
    );
    assert_eq!(
        redact_request_body(b"", &redactor, &mut hits),
        BodyOutcome::Unchanged
    );
    assert!(hits.is_empty());
}

#[test]
fn lone_surrogates_are_tolerated_and_secrets_still_redacted() {
    // 截断的 emoji（孤立高位代理）、孤立低位代理、正常代理对、被转义的反斜杠各一个。
    let raw = format!(
        r#"{{"messages":[{{"role":"user","content":"cut \ud83d here {KEY} \ude00 ok \ud83d\ude00 lit \\ud83d"}}]}}"#
    );
    let redactor = Redactor::new([3; 32]);
    let mut hits = Vec::new();
    let BodyOutcome::Changed(out) = redact_request_body(raw.as_bytes(), &redactor, &mut hits)
    else {
        panic!("expected the secret to be redacted despite lone surrogates");
    };
    let out: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let text = out["messages"][0]["content"].as_str().unwrap();
    assert!(!text.contains(KEY));
    assert!(text.contains("cut \u{fffd} here"));
    assert!(text.contains("\u{fffd} ok \u{1f600} lit \\ud83d"), "{text}");
}

#[test]
fn sanitizer_leaves_valid_json_untouched() {
    let raw = br#"{"a":"\ud83d\ude00 \\ud83d","b":"\u0041"}"#;
    assert!(matches!(sanitize_lone_surrogates(raw), Cow::Borrowed(_)));
}

#[test]
fn overflowing_numbers_are_reported_as_not_json() {
    let redactor = Redactor::new([3; 32]);
    let mut hits = Vec::new();
    let raw =
        format!(r#"{{"temperature":1e400,"messages":[{{"role":"user","content":"{KEY}"}}]}}"#);
    assert_eq!(
        redact_request_body(raw.as_bytes(), &redactor, &mut hits),
        BodyOutcome::NotJson
    );
}
