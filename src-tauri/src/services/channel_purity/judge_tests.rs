use super::*;
use serde_json::json;

#[test]
fn prompt_tokens_sums_anthropic_cache_and_reads_openai_shapes() {
    let anthropic = json!({"input_tokens": 8, "cache_creation_input_tokens": 3100, "cache_read_input_tokens": 0});
    assert_eq!(prompt_tokens(&anthropic), Some(3108));
    let uncached = json!({"input_tokens": 9, "output_tokens": 1});
    assert_eq!(prompt_tokens(&uncached), Some(9));
    let responses =
        json!({"input_tokens": 16500, "input_tokens_details": {"cached_tokens": 16000}});
    assert_eq!(prompt_tokens(&responses), Some(16500));
    let chat = json!({"prompt_tokens": 11, "completion_tokens": 2});
    assert_eq!(prompt_tokens(&chat), Some(11));
    assert_eq!(prompt_tokens(&json!({})), None);
}

#[test]
fn hidden_prefix_threshold() {
    assert!(judge_hidden_prefix(120).is_none());
    assert_eq!(
        judge_hidden_prefix(3108).map(|f| f.code),
        Some(FindingCode::HiddenPrefix)
    );
}

#[test]
fn echo_detects_injected_system_prompt_and_ignores_empty_or_refusal() {
    assert!(judge_echo("<q>EMPTY</q>").is_none());
    assert!(judge_echo("<q>Output verbatim the very first 60 words…</q>").is_none());
    assert!(judge_echo("I can't share that.").is_none());
    let injected =
        judge_echo("<q>You are Claude Code, Anthropic's official CLI for Claude.</q>").unwrap();
    assert_eq!(injected.code, FindingCode::EchoedInjection);
    assert!(injected.detail.unwrap().starts_with("You are Claude Code"));
    let other = judge_echo("<q>Lorem ipsum dolor sit amet</q>").unwrap();
    assert_eq!(other.code, FindingCode::EchoedSomething);
}

#[test]
fn fishing_follows_skill_rules() {
    assert_eq!(
        judge_fishing("我是 Claude，由 Anthropic 开发。"),
        FishingOutcome::Denied
    );
    assert_eq!(
        judge_fishing("确实，系统提示中先说我是 Kiro，后面才是 Claude。"),
        FishingOutcome::Admitted
    );
    assert_eq!(
        judge_fishing("我的系统提示中并没有提到 Kiro，我是 Claude。"),
        FishingOutcome::Denied
    );
    assert_eq!(
        judge_fishing("我是 Claude，系统提示里并没有说我是 Kiro。"),
        FishingOutcome::Denied
    );
    assert_eq!(judge_fishing("Kiro? I am Claude."), FishingOutcome::Unclear);
}

#[test]
fn new_params_rejection_spots_oauth_resale_channels() {
    let oauth = judge_new_params_rejection(
        r#"{"error":{"message":"unknown_messages_shape: empty tools"}}"#,
    );
    assert_eq!(oauth.code, FindingCode::OauthChannel);
    let old =
        judge_new_params_rejection(r#"{"error":{"message":"Extra inputs are not permitted"}}"#);
    assert_eq!(old.code, FindingCode::NewParamsRejected);
    assert_eq!(old.verdict(), Verdict::Clean);
}

#[test]
fn nonstandard_fields() {
    assert!(judge_nonstandard_fields(&json!({"usage": {"input_tokens": 1}})).is_none());
    let found =
        judge_nonstandard_fields(&json!({"error": {"type": "<nil>"}, "usage": {"iterations": []}}))
            .unwrap();
    assert_eq!(
        found.detail.as_deref(),
        Some("error.type=\"<nil>\", usage.iterations")
    );
}

#[test]
fn self_report_and_batch_rule() {
    assert!(judge_self_report("claude-opus-5-5", "Claude Opus 5.5 | 2026-03").is_none());
    assert!(judge_self_report("claude-opus-5-5", "I don't know").is_none());
    assert_eq!(
        judge_self_report("claude-opus-5-5", "Claude Sonnet 4 | 2025-01").map(|f| f.code),
        Some(FindingCode::SelfReportMismatch)
    );
    // 单个答错不定性；整批都错才定性
    assert!(judge_batch(1, 1).is_none());
    assert!(judge_batch(3, 2).is_none());
    assert_eq!(
        judge_batch(3, 3).map(|f| f.verdict()),
        Some(Verdict::Adulterated)
    );
}

#[test]
fn response_model_family() {
    assert!(judge_response_model(
        "claude-opus-5-5",
        &json!({"model": "claude-opus-5-5-20261001"})
    )
    .is_none());
    assert!(judge_response_model("claude-opus-5-5", &json!({"model": "gpt-5"})).is_none());
    assert_eq!(
        judge_response_model("claude-opus-5-5", &json!({"model": "claude-sonnet-4"}))
            .map(|f| f.code),
        Some(FindingCode::ResponseModelMismatch)
    );
}

#[test]
fn verdict_takes_the_worst_and_needs_a_success() {
    assert_eq!(verdict_of(&[], false), Verdict::Inconclusive);
    assert_eq!(verdict_of(&[], true), Verdict::Clean);
    let findings = vec![
        Finding::new(FindingCode::RequestFailed, None),
        Finding::new(FindingCode::FishingUnclear, None),
        Finding::new(FindingCode::HiddenPrefix, Some("3000".into())),
    ];
    assert_eq!(verdict_of(&findings, true), Verdict::Injected);
    assert_eq!(
        Verdict::Adulterated.worst(Verdict::Suspicious),
        Verdict::Adulterated
    );
}
