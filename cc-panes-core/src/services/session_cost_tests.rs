use super::*;
use serde_json::json;
use std::io::Write;

fn reader(cli: &str) -> &'static dyn CostReader {
    crate::services::cli_sessions::store(cli)
        .and_then(|store| store.cost_reader())
        .unwrap()
}

const EPSILON: f64 = 1e-9;

fn assert_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < EPSILON,
        "expected {expected}, got {actual}"
    );
}

fn claude_line(id: &str, model: &str, usage: Value) -> String {
    format!(
        "{}\n",
        json!({
            "type": "assistant",
            "requestId": format!("req-{id}"),
            "message": { "id": id, "model": model, "usage": usage },
        })
    )
}

fn token_count(total: Value, last: Value) -> String {
    format!(
        "{}\n",
        json!({
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": { "total_token_usage": total, "last_token_usage": last },
            },
        })
    )
}

fn append(path: &Path, content: &str) {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(content.as_bytes()).unwrap();
}

#[test]
fn longest_key_wins_and_platform_prefixes_are_removed() {
    assert_eq!(
        find_price("claude-opus-5-5").unwrap().key,
        "claude-opus-5-5"
    );
    assert_eq!(find_price("claude-opus-5").unwrap().key, "claude-opus-5");
    assert_eq!(
        find_price("us.anthropic.claude-opus-5-5-v1:0").unwrap().key,
        "claude-opus-5-5"
    );
    assert_eq!(
        find_price("claude-opus-4-5@20251101").unwrap().key,
        "claude-opus-4-5"
    );
    assert_eq!(
        find_price("claude-opus-4-20250514").unwrap().key,
        "claude-opus-4"
    );
    assert_eq!(
        find_price("claude-opus-5-5[1m]").unwrap().key,
        "claude-opus-5-5"
    );
    assert_eq!(find_price("openai/gpt-6-sol").unwrap().key, "gpt-6-sol");
    assert_eq!(find_price("gpt-5.5-pro").unwrap().key, "gpt-5.5-pro");
    assert_eq!(
        find_price("gpt-6.1-sol-2026-09-01").unwrap().key,
        "gpt-6.1-sol"
    );
}

#[test]
fn unlisted_models_have_no_price() {
    for model in [
        "deepseek-v4-pro",
        "claude-opus-55",
        "gpt-6.2-sol",
        "",
        "<synthetic>",
    ] {
        assert!(find_price(model).is_none(), "{model} must not be priced");
    }
}

#[test]
fn claude_call_uses_ttl_specific_write_prices() {
    let call = claude_call_tokens(&json!({
        "input_tokens": 1_000_000,
        "output_tokens": 1_000_000,
        "cache_read_input_tokens": 1_000_000,
        "cache_creation_input_tokens": 3_000_000,
        "cache_creation": {
            "ephemeral_5m_input_tokens": 1_000_000,
            "ephemeral_1h_input_tokens": 2_000_000,
        },
    }));
    // input 4 + output 20 + read 0.20 + 5m 5 + 1h 2*8
    assert_close(price_call("claude-opus-5-5", &call).unwrap(), 45.20);
}

#[test]
fn writes_without_a_ttl_breakdown_use_the_short_price() {
    let call = claude_call_tokens(&json!({
        "input_tokens": 0,
        "cache_creation_input_tokens": 1_000_000,
    }));
    assert_eq!(call.write_short, 1_000_000);
    assert_close(price_call("claude-opus-5-5", &call).unwrap(), 5.0);
}

#[test]
fn fast_geo_and_web_search_modifiers_apply() {
    let base = CallTokens {
        input: 1_000_000,
        ..CallTokens::default()
    };
    let fast = CallTokens {
        fast_mode: true,
        ..base
    };
    let us = CallTokens {
        us_geo: true,
        ..base
    };
    let searched = CallTokens {
        web_searches: 3,
        ..base
    };
    assert_close(price_call("claude-opus-5-5", &fast).unwrap(), 8.0);
    assert_close(price_call("claude-opus-5-5", &us).unwrap(), 4.4);
    assert_close(price_call("claude-opus-5-5", &searched).unwrap(), 4.03);
    // 不支持 fast mode 的模型不加价。
    assert_close(price_call("claude-sonnet-5-5", &fast).unwrap(), 2.0);
}

#[test]
fn long_context_tier_applies_to_the_whole_request() {
    let at_threshold = CallTokens {
        read: HAIKU_LONG_CONTEXT_ABOVE,
        ..CallTokens::default()
    };
    let over_threshold = CallTokens {
        read: HAIKU_LONG_CONTEXT_ABOVE,
        input: 1,
        ..CallTokens::default()
    };
    assert_close(
        price_call("claude-haiku-5-5", &at_threshold).unwrap(),
        0.001,
    );
    assert_close(
        price_call("claude-haiku-5-5", &over_threshold).unwrap(),
        0.005 + 0.5 / 1_000_000.0,
    );
    let codex_long = CodexTotals {
        input: 300_000,
        cached: 200_000,
        write: 0,
        output: 1_000,
    }
    .to_call();
    // (100k * $20 + 200k * $2 + 1k * $75) / 1M
    assert_close(price_call("gpt-6-astra", &codex_long).unwrap(), 2.475);
}

#[test]
fn streamed_duplicates_count_once_with_the_final_usage() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("session.jsonl");
    append(
        &path,
        &claude_line(
            "m1",
            "claude-opus-5-5",
            json!({"input_tokens": 10, "output_tokens": 1}),
        ),
    );
    append(
        &path,
        &claude_line(
            "m1",
            "claude-opus-5-5",
            json!({"input_tokens": 10, "output_tokens": 500}),
        ),
    );
    let mut ledger = CostLedger::default();
    ledger.refresh(reader("claude"), &path, &[]).unwrap();
    let totals = ledger.totals();
    assert_eq!(totals.calls, 1);
    assert_eq!(totals.input_tokens, 10);
    assert_eq!(totals.output_tokens, 500);
}

#[test]
fn duplicate_lines_across_polls_still_replace_instead_of_adding() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("session.jsonl");
    let mut ledger = CostLedger::default();
    append(
        &path,
        &claude_line(
            "m1",
            "claude-opus-5-5",
            json!({"input_tokens": 10, "output_tokens": 1}),
        ),
    );
    ledger.refresh(reader("claude"), &path, &[]).unwrap();
    append(
        &path,
        &claude_line(
            "m1",
            "claude-opus-5-5",
            json!({"input_tokens": 10, "output_tokens": 500}),
        ),
    );
    ledger.refresh(reader("claude"), &path, &[]).unwrap();
    assert_eq!(ledger.totals().output_tokens, 500);
}

#[test]
fn a_half_written_line_is_read_once_it_is_complete() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("session.jsonl");
    let line = claude_line("m1", "claude-opus-5-5", json!({"input_tokens": 10}));
    let (head, tail) = line.split_at(line.len() / 2);
    append(&path, head);
    let mut ledger = CostLedger::default();
    ledger.refresh(reader("claude"), &path, &[]).unwrap();
    assert_eq!(ledger.totals().calls, 0);
    append(&path, tail);
    ledger.refresh(reader("claude"), &path, &[]).unwrap();
    assert_eq!(ledger.totals().calls, 1);
}

#[test]
fn truncated_transcript_resets_the_ledger() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("session.jsonl");
    append(
        &path,
        &claude_line("old-1", "claude-opus-5-5", json!({"input_tokens": 10})),
    );
    append(
        &path,
        &claude_line("old-2", "claude-opus-5-5", json!({"input_tokens": 10})),
    );
    let mut ledger = CostLedger::default();
    ledger.refresh(reader("claude"), &path, &[]).unwrap();
    fs::write(
        &path,
        claude_line("new", "claude-opus-5-5", json!({"input_tokens": 7})),
    )
    .unwrap();
    ledger.refresh(reader("claude"), &path, &[]).unwrap();
    let totals = ledger.totals();
    assert_eq!(totals.calls, 1);
    assert_eq!(totals.input_tokens, 7);
}

#[test]
fn subagent_files_add_to_the_session_and_a_missing_one_is_ignored() {
    let temp = tempfile::tempdir().unwrap();
    let main = temp.path().join("session.jsonl");
    let side = temp.path().join("agent-1.jsonl");
    append(
        &main,
        &claude_line("m1", "claude-opus-5-5", json!({"input_tokens": 1_000_000})),
    );
    append(
        &side,
        &claude_line("s1", "claude-haiku-5-5", json!({"input_tokens": 1_000_000})),
    );
    let missing = temp.path().join("gone.jsonl");
    let mut ledger = CostLedger::default();
    ledger
        .refresh(reader("claude"), &main, &[side, missing])
        .unwrap();
    let totals = ledger.totals();
    assert_eq!(totals.calls, 2);
    // Haiku 超过 100k 走高价：$0.50/M
    assert_close(totals.cost_usd.unwrap(), 4.5);
    assert_eq!(totals.models[0].model, "claude-opus-5-5");
}

#[test]
fn missing_main_transcript_is_an_error() {
    let temp = tempfile::tempdir().unwrap();
    let mut ledger = CostLedger::default();
    assert!(ledger
        .refresh(reader("claude"), &temp.path().join("nope.jsonl"), &[])
        .is_err());
}

#[test]
fn unknown_models_are_flagged_without_hiding_priced_usage() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("session.jsonl");
    append(
        &path,
        &claude_line("m1", "claude-opus-5-5", json!({"input_tokens": 1_000_000})),
    );
    append(
        &path,
        &claude_line("m2", "deepseek-v4-pro", json!({"input_tokens": 1_000_000})),
    );
    let mut ledger = CostLedger::default();
    ledger.refresh(reader("claude"), &path, &[]).unwrap();
    let totals = ledger.totals();
    assert_close(totals.cost_usd.unwrap(), 4.0);
    assert!(totals.has_unpriced_usage);
    assert_eq!(totals.input_tokens, 2_000_000);
    assert_eq!(totals.models.last().unwrap().cost_usd, None);
}

#[test]
fn only_unknown_models_means_no_cost() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("session.jsonl");
    append(
        &path,
        &claude_line("m1", "deepseek-v4-pro", json!({"input_tokens": 5})),
    );
    let mut ledger = CostLedger::default();
    ledger.refresh(reader("claude"), &path, &[]).unwrap();
    assert_eq!(ledger.totals().cost_usd, None);
}

#[test]
fn synthetic_and_non_assistant_lines_are_ignored() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("session.jsonl");
    append(
        &path,
        &claude_line("m1", "<synthetic>", json!({"input_tokens": 5})),
    );
    append(
        &path,
        &format!(
            "{}\n",
            json!({"type": "user", "message": {"id": "u", "usage": {"input_tokens": 5}}})
        ),
    );
    append(&path, "not json but mentions \"usage\"\n");
    let mut ledger = CostLedger::default();
    ledger.refresh(reader("claude"), &path, &[]).unwrap();
    assert_eq!(ledger.totals().calls, 0);
}

#[test]
fn codex_repeated_token_counts_are_not_new_requests() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("rollout.jsonl");
    let usage = json!({
        "input_tokens": 22_451,
        "cached_input_tokens": 13_056,
        "cache_write_input_tokens": 0,
        "output_tokens": 155,
    });
    append(
        &path,
        &format!(
            "{}\n",
            json!({"type": "turn_context", "payload": {"model": "gpt-6.1-sol"}})
        ),
    );
    append(&path, &token_count(usage.clone(), usage.clone()));
    append(&path, &token_count(usage.clone(), usage));
    let mut ledger = CostLedger::default();
    ledger.refresh(reader("codex"), &path, &[]).unwrap();
    let totals = ledger.totals();
    assert_eq!(totals.calls, 1);
    assert_eq!(totals.input_tokens, 22_451 - 13_056);
    assert_eq!(totals.cache_read_tokens, 13_056);
    assert_eq!(totals.models[0].model, "gpt-6.1-sol");
    // (9395 * $2 + 13056 * $0.10 + 155 * $10) / 1M
    assert_close(totals.cost_usd.unwrap(), 0.0216456);
}

#[test]
fn codex_without_last_usage_falls_back_to_the_total_delta() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("rollout.jsonl");
    for total in [100, 300] {
        append(
            &path,
            &format!(
                "{}\n",
                json!({
                    "type": "event_msg",
                    "payload": {
                        "type": "token_count",
                        "info": { "total_token_usage": {"input_tokens": total} },
                    },
                })
            ),
        );
    }
    let mut ledger = CostLedger::default();
    ledger.refresh(reader("codex"), &path, &[]).unwrap();
    let totals = ledger.totals();
    assert_eq!(totals.calls, 2);
    assert_eq!(totals.input_tokens, 300);
    assert!(totals.has_unpriced_usage, "no turn_context means no model");
}

#[test]
fn codex_token_count_without_info_is_skipped() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("rollout.jsonl");
    append(
        &path,
        &format!(
            "{}\n",
            json!({"type": "event_msg", "payload": {"type": "token_count", "info": null}})
        ),
    );
    let mut ledger = CostLedger::default();
    ledger.refresh(reader("codex"), &path, &[]).unwrap();
    assert_eq!(ledger.totals().calls, 0);
}

#[test]
fn codex_rate_limits_follow_the_latest_token_count() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("rollout.jsonl");
    let limits = |used: f64| {
        format!(
            "{}\n",
            json!({
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": null,
                    "rate_limits": {"primary": {"used_percent": used, "window_minutes": 300, "resets_at": 1_900_000_000}},
                },
            })
        )
    };
    let mut ledger = CostLedger::default();
    append(&path, &limits(10.0));
    ledger.refresh(reader("codex"), &path, &[]).unwrap();
    assert_eq!(ledger.rate_limits().unwrap().windows[0].used_percent, 10.0);
    append(&path, &limits(55.0));
    ledger.refresh(reader("codex"), &path, &[]).unwrap();
    let latest = ledger.rate_limits().unwrap();
    assert_eq!(latest.windows[0].used_percent, 55.0);
    assert_eq!(latest.windows[0].resets_at, Some(1_900_000_000_000));
    assert_eq!(
        ledger.totals().calls,
        0,
        "limit-only events are not requests"
    );
}

#[test]
fn claude_transcripts_carry_no_rate_limits() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("session.jsonl");
    append(
        &path,
        &claude_line(
            "msg_1",
            "claude-sonnet-4-5",
            json!({"input_tokens": 10, "output_tokens": 5}),
        ),
    );
    let mut ledger = CostLedger::default();
    ledger.refresh(reader("claude"), &path, &[]).unwrap();
    assert!(ledger.rate_limits().is_none());
}
