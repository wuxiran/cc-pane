//! 从 cc-panes-core 的 terminal_service_tests 随宿主搬来的纯宿主用例。

use super::*;

// --- strip_conpty_artifacts 单元测试 (不依赖 cfg(windows)) ---

#[test]
fn test_strip_conpty_artifacts() {
    let cat = |parts: &[&[u8]]| parts.concat();
    let cases: Vec<(&str, Vec<u8>, Vec<u8>)> = vec![
        // 模式 A: \x08 <char> \x1b[7m <space>
        // 实际场景: ConPTY 光标重绘 → 退格 + 重绘字符 '2' + 反显空格
        (
            "pattern A should be fully stripped",
            b"\x08\x32\x1b\x5b\x37\x6d\x20".to_vec(),
            vec![],
        ),
        // 有效数据 + 模式 A + 有效数据
        (
            "pattern A with surrounding data",
            cat(&[b"hello", b"\x08\x32\x1b\x5b\x37\x6d\x20", b"world"]),
            b"helloworld".to_vec(),
        ),
        // 模式 D: style-only 空闲帧
        (
            "pattern D (style-only) should be stripped",
            CONPTY_STYLE_ONLY.to_vec(),
            vec![],
        ),
        // 光标重绘: \x1b[27m + \x08 '2' \x1b[7m ' '
        // \x1b[27m 不再被剥离（它是合法的 SGR "关闭反显"），模式 A 仍会被剥离
        (
            "ESC[27m should pass through, only pattern A stripped",
            cat(&[b"\x1b\x5b\x32\x37\x6d", b"\x08\x32\x1b\x5b\x37\x6d\x20"]),
            b"\x1b[27m".to_vec(),
        ),
        (
            "normal data preserved",
            b"echo hello world\r\n".to_vec(),
            b"echo hello world\r\n".to_vec(),
        ),
        // ESC[21;6H + '2' + \x1b[7m + ' ' + style-only
        // \x1b[7m + ' ' 不再被剥离（合法 SGR 反显+空格），模式 D 仍会被剥离
        (
            "CSI with cursor style suffix",
            cat(&[b"\x1b[21;6H2", b"\x1b\x5b\x37\x6d\x20", CONPTY_STYLE_ONLY]),
            b"\x1b[21;6H2\x1b[7m ".to_vec(),
        ),
        // 多个伪影连续出现，\x1b[27m 透传，模式 A 剥离
        (
            "multiple artifacts in sequence",
            cat(&[
                b"\x1b\x5b\x32\x37\x6d",
                b"\x08\x61\x1b\x5b\x37\x6d\x20",
                b"\x1b\x5b\x32\x37\x6d",
                b"\x08\x62\x1b\x5b\x37\x6d\x20",
            ]),
            b"\x1b[27m\x1b[27m".to_vec(),
        ),
        // 合法反显序列不应被破坏：\x1b[7m text \x1b[27m
        // 这是 vim/less/htop 等 TUI 应用的标准用法
        (
            "legitimate reverse video sequences must pass through unchanged",
            b"\x1b[7m highlighted text \x1b[27m normal text".to_vec(),
            b"\x1b[7m highlighted text \x1b[27m normal text".to_vec(),
        ),
    ];
    for (label, input, expected) in cases {
        assert_eq!(strip_conpty_artifacts(&input), expected, "{label}");
    }
}

// --- trailing_partial_len 单元测试 ---

#[test]
fn test_trailing_partial_len() {
    let cases: [(&[u8], usize); 4] = [
        (b"hello", 0),
        // 末尾是 \x1b — 可能是模式 B/C/D 的开头
        (b"hello\x1b", 1),
        // 末尾 \x08 — 模式 A 的开头
        (b"hello\x08", 1),
        // 末尾 \x1b[39m — 模式 D 的前 5 字节
        (b"data\x1b\x5b\x33\x39\x6d", 5),
    ];
    for (input, expected) in cases {
        assert_eq!(trailing_partial_len(input), expected, "input: {input:?}");
    }
}

// --- UTF-8 安全处理测试 ---

#[test]
fn test_utf8_safe_complete_chunks() {
    let cases: [(&[u8], &str); 3] = [
        (b"hello", "hello"),
        ("你好".as_bytes(), "你好"),
        // GBK 输出解码
        (b"\xd6\xd0\xce\xc4 ABC", "中文 ABC"),
    ];
    for (input, expected) in cases {
        let mut carry = Vec::new();
        let result = utf8_safe_process(input, &mut carry);
        assert_eq!(result, Some(expected.to_string()));
        assert!(carry.is_empty());
    }
}

#[test]
fn test_utf8_safe_split_chunks() {
    // UTF-8 多字节被拆开
    let mut carry = Vec::new();
    let full = "你".as_bytes(); // 3 bytes: E4 BD A0
                                // 只发送前 2 字节
    let result1 = utf8_safe_process(&full[..2], &mut carry);
    assert_eq!(result1, None);
    assert_eq!(carry.len(), 2);
    // 发送剩余 1 字节
    let result2 = utf8_safe_process(&full[2..], &mut carry);
    assert_eq!(result2, Some("你".to_string()));
    assert!(carry.is_empty());

    // GBK 双字节被拆开
    let mut carry = Vec::new();
    let result1 = utf8_safe_process(b"\xd6", &mut carry);
    assert_eq!(result1, None);
    assert_eq!(carry, b"\xd6");
    let result2 = utf8_safe_process(b"\xd0\xce\xc4", &mut carry);
    assert_eq!(result2, Some("中文".to_string()));
    assert!(carry.is_empty());
}

// --- sanitize_windows_output 集成测试 (cfg(windows)) ---

#[test]
#[cfg(windows)]
fn test_sanitize_strips_cursor_style() {
    // \x1b[7m + 空格 现在透传，模式 D 仍被剥离
    let mut state = WindowsOutputSanitizeState::default();
    let chunk = b"\x1b[21;6H2\x1b[7m \x1b[39m\x1b[49m\x1b[59m\x1b[0m\x1b[?25l";
    let output = sanitize_windows_output(chunk, &mut state, false);
    assert_eq!(output, b"\x1b[21;6H2\x1b[7m ");
}

#[test]
#[cfg(windows)]
fn test_sanitize_drops_style_noise() {
    let mut state = WindowsOutputSanitizeState::default();
    let output = sanitize_windows_output(CONPTY_STYLE_ONLY, &mut state, false);
    assert!(output.is_empty());
}

#[test]
#[cfg(windows)]
fn test_sanitize_disabled() {
    let mut state = WindowsOutputSanitizeState::default();
    let output = sanitize_windows_output(CONPTY_STYLE_ONLY, &mut state, true);
    assert_eq!(output, CONPTY_STYLE_ONLY);
}

#[test]
#[cfg(windows)]
fn test_sanitize_cross_chunk_artifacts() {
    let mut state = WindowsOutputSanitizeState::default();
    // 模式 D 被拆分到两个 chunk，\x1b[7m + 空格 现在透传
    let part1 = b"abc\x1b[7m \x1b[39m\x1b[49m";
    let part2 = b"\x1b[59m\x1b[0m\x1b[?25l";

    let out1 = sanitize_windows_output(part1, &mut state, false);
    let out2 = sanitize_windows_output(part2, &mut state, false);

    assert_eq!(out1, b"abc\x1b[7m ");
    assert!(out2.is_empty());
}

#[test]
#[cfg(windows)]
fn test_sanitize_cursor_redraw_with_variable_char() {
    // \x1b[27m 现在透传（合法 SGR），模式 A 仍被剥离
    let mut state = WindowsOutputSanitizeState::default();

    // 第一个 chunk: \x1b[27m — 透传
    let out = sanitize_windows_output(b"\x1b[27m", &mut state, false);
    assert_eq!(out, b"\x1b[27m");

    // 第二个 chunk: \x08 '2' \x1b[7m ' ' (模式 A) — 剥离
    let out = sanitize_windows_output(b"\x08\x32\x1b\x5b\x37\x6d\x20", &mut state, false);
    assert!(
        out.is_empty(),
        "cursor redraw with variable char '2' should be fully stripped"
    );
}

#[test]
#[cfg(windows)]
fn test_sanitize_repeated_cursor_redraw_no_leak() {
    // 模拟 ConPTY 对单次按键发送两轮光标重绘
    // \x1b[27m 透传，模式 A 剥离
    let mut state = WindowsOutputSanitizeState::default();

    // 第一轮
    let out = sanitize_windows_output(b"\x1b[27m", &mut state, false);
    assert_eq!(out, b"\x1b[27m");
    let out = sanitize_windows_output(b"\x08\x6b\x1b\x5b\x37\x6d\x20", &mut state, false);
    assert!(out.is_empty(), "first cursor redraw 'k' should be stripped");

    // 第二轮（重复）
    let out = sanitize_windows_output(b"\x1b[27m", &mut state, false);
    assert_eq!(out, b"\x1b[27m");
    let out = sanitize_windows_output(b"\x08\x6b\x1b\x5b\x37\x6d\x20", &mut state, false);
    assert!(
        out.is_empty(),
        "repeated cursor redraw 'k' should also be stripped"
    );
}

#[test]
#[cfg(windows)]
fn test_sanitize_real_data_with_valid_content() {
    // 有效 CSI 定位 + 字符 + \x1b[7m 空格（透传）+ 模式 D（剥离）
    let mut state = WindowsOutputSanitizeState::default();
    let mut chunk = Vec::new();
    chunk.extend_from_slice(b"\x1b[21;6H2"); // 有效：光标移动 + 字符 '2'
    chunk.extend_from_slice(b"\x1b\x5b\x37\x6d\x20"); // 合法 SGR 7 + 空格 — 透传
    chunk.extend_from_slice(CONPTY_STYLE_ONLY); // 模式 D — 剥离
    let output = sanitize_windows_output(&chunk, &mut state, false);
    assert_eq!(
        output, b"\x1b[21;6H2\x1b[7m ",
        "valid CSI + SGR preserved, only style-only frame stripped"
    );
}
