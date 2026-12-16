use super::*;

#[test]
fn suffix_200k_and_empty_return_unchanged() {
    // 200k / 空 / "custom" 是「不拼」的语义；其它（包括 100k / 500k / 1m）都拼。
    assert_eq!(
        apply_context_size_suffix("claude-sonnet", "200k"),
        "claude-sonnet"
    );
    assert_eq!(
        apply_context_size_suffix("claude-sonnet", ""),
        "claude-sonnet"
    );
    assert_eq!(
        apply_context_size_suffix("claude-sonnet", "custom"),
        "claude-sonnet"
    );
    assert_eq!(
        apply_context_size_suffix("claude-sonnet", "  "),
        "claude-sonnet"
    );
}

#[test]
fn suffix_appends_brackets_for_other_sizes() {
    assert_eq!(
        apply_context_size_suffix("MiniMax-M3-highspeed", "1m"),
        "MiniMax-M3-highspeed[1m]"
    );
    assert_eq!(
        apply_context_size_suffix("claude-opus-4-7", "500k"),
        "claude-opus-4-7[500k]"
    );
    assert_eq!(
        apply_context_size_suffix("gpt-5.4", "100000"),
        "gpt-5.4[100000]"
    );
}

#[test]
fn suffix_is_idempotent_when_already_present() {
    assert_eq!(
        apply_context_size_suffix("claude-opus-4-7[1m]", "1m"),
        "claude-opus-4-7[1m]"
    );
    // 已有不同后缀时仍会再拼（不防这种情况——保持简单，与 ccpanel 一致）
}

#[test]
fn suffix_trims_input() {
    assert_eq!(apply_context_size_suffix("model", "  1m  "), "model[1m]");
}

#[test]
fn parse_size_recognises_k_and_m_suffixes() {
    assert_eq!(parse_context_size_tokens("1m"), 1_000_000);
    assert_eq!(parse_context_size_tokens("500k"), 500_000);
    assert_eq!(parse_context_size_tokens("200k"), 200_000);
    assert_eq!(parse_context_size_tokens("100000"), 100_000);
    assert_eq!(parse_context_size_tokens("2M"), 2_000_000);
}

#[test]
fn parse_size_returns_zero_for_unknown() {
    assert_eq!(parse_context_size_tokens(""), 0);
    assert_eq!(parse_context_size_tokens("custom"), 0);
    assert_eq!(parse_context_size_tokens("garbage"), 0);
    assert_eq!(parse_context_size_tokens("1000000m"), 0); // 上限 100m 防误配
}

#[test]
fn parse_from_model_extracts_suffix() {
    assert_eq!(
        parse_context_window_from_model("claude-opus-4-7[1m]"),
        1_000_000
    );
    assert_eq!(
        parse_context_window_from_model("MiniMax-M3-highspeed[500k]"),
        500_000
    );
    assert_eq!(parse_context_window_from_model("plain"), 0);
    assert_eq!(parse_context_window_from_model("trailing["), 0);
}
