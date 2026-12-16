use super::*;

#[test]
fn count_thinking_blocks_cases() {
    let thinking_and_redacted = r#"{"message":{"content":[
            {"type":"thinking","thinking":"..."},
            {"type":"text","text":"hi"},
            {"type":"redacted_thinking","data":"..."}
        ]}}"#
        .replace('\n', "");
    let cases = [
        // thinking 与 redacted_thinking 都计数
        (thinking_and_redacted.as_str(), 2),
        // 纯文本内容
        (
            r#"{"message":{"content":[{"type":"text","text":"hello"}]}}"#,
            0,
        ),
        // 非法 JSON
        ("not json at all", 0),
        // content 不是数组
        (r#"{"message":{"content":"plain string"}}"#, 0),
        // 没有 message
        (r#"{"type":"summary","summary":"..."}"#, 0),
    ];
    for (line, expected) in cases {
        assert_eq!(count_thinking_blocks(line), expected, "line: {line}");
    }
}
