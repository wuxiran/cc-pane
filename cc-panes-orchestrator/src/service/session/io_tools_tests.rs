use super::*;

#[test]
fn decode_terminal_escapes_cases() {
    let cases = [
        // 模型写 "\\x03" 时到达的是字面 \ x 0 3。
        ("\\x03", "\u{3}"),
        ("\\u001b[Z", "\u{1b}[Z"),
        ("\\e", "\u{1b}"),
        ("\\r", "\r"),
        ("\\n\\t\\0", "\n\t\u{0}"),
        // 想发字面 \x03 的用户写 \\x03（JSON 里是 "\\\\x03"）。
        ("\\\\x03", "\\x03"),
        ("C:\\\\tmp", "C:\\tmp"),
        // 非转义序列原样保留，不吞字符。
        ("\\q", "\\q"),
        ("\\xZZ", "\\xZZ"),
        ("\\u12", "\\u12"),
        ("trailing\\", "trailing\\"),
    ];
    for (input, expected) in cases {
        assert_eq!(decode_terminal_escapes(input), expected, "input: {input:?}");
    }

    // 已经是真控制字节的输入不受影响（不含反斜杠）。
    for raw in ["\u{1b}", "\u{1b}[Z", "\u{3}", "\r", "hello world"] {
        assert_eq!(decode_terminal_escapes(raw), raw);
        assert_eq!(decode_terminal_escapes(&decode_terminal_escapes(raw)), raw);
    }
}
