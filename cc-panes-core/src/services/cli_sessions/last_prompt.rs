//! 从会话记录里取用户最后说的一句话（侧栏「最后提示」、布局条气泡）。
//! 过滤和截断规则与 hook 载荷共用，两边看到的是同一句。
use crate::services::agent_transcript::prompt_origin::{
    is_injected_prompt, labelled_origin, PromptOrigin,
};
use serde_json::Value;

pub fn should_skip_prompt(text: &str) -> bool {
    text.starts_with("[Request interrupted")
        || text.starts_with("Implement the following plan")
        || text.len() < 5
        || is_injected_prompt(text)
}

pub fn truncate_prompt(text: &str) -> String {
    text.chars().take(200).collect()
}

/// 从 Claude session jsonl 内容中提取最后一条有效用户 prompt（纯函数，便于测试）
pub(super) fn claude_last_prompt(content: &str) -> Option<String> {
    for line in content.lines().rev() {
        let parsed: Result<Value, _> = serde_json::from_str(line);
        let json = match parsed {
            Ok(value) => value,
            Err(_) => continue,
        };

        if json.get("type").and_then(|t| t.as_str()) != Some("user") {
            continue;
        }
        if json.get("data").is_some() || labelled_origin(&json) == Some(PromptOrigin::Injected) {
            continue;
        }

        if let Some(message) = json.get("message") {
            if let Some(content_str) = message.get("content").and_then(|c| c.as_str()) {
                if should_skip_prompt(content_str) {
                    continue;
                }
                return Some(truncate_prompt(content_str));
            }

            if let Some(content_arr) = message.get("content").and_then(|c| c.as_array()) {
                for item in content_arr {
                    if item.get("type").and_then(|t| t.as_str()) == Some("text") {
                        if let Some(text) = item.get("text").and_then(|t| t.as_str()) {
                            if should_skip_prompt(text) {
                                continue;
                            }
                            return Some(truncate_prompt(text));
                        }
                    }
                }
            }
        }
    }

    None
}

/// 从 Codex session jsonl 行中提取最后一条有效用户 prompt（纯函数，便于测试）
pub(super) fn codex_last_prompt<I>(lines: I) -> Option<String>
where
    I: IntoIterator<Item = String>,
{
    // 只保留最后一条，不累积全部候选 prompt
    let mut last_prompt = None;

    for line in lines {
        let json: Value = match serde_json::from_str(&line) {
            Ok(json) => json,
            Err(_) => continue,
        };

        if json.get("type").and_then(|t| t.as_str()) != Some("response_item") {
            continue;
        }
        let payload = match json.get("payload") {
            Some(payload) => payload,
            None => continue,
        };
        if payload.get("type").and_then(|t| t.as_str()) != Some("message") {
            continue;
        }
        if payload.get("role").and_then(|role| role.as_str()) != Some("user") {
            continue;
        }
        let content = match payload.get("content").and_then(|value| value.as_array()) {
            Some(content) => content,
            None => continue,
        };
        let mut merged = Vec::new();
        for item in content {
            if item.get("type").and_then(|t| t.as_str()) != Some("input_text") {
                continue;
            }
            if let Some(text) = item.get("text").and_then(|t| t.as_str()) {
                let trimmed = text.trim();
                if trimmed.is_empty() || should_skip_prompt(trimmed) {
                    continue;
                }
                merged.push(trimmed.to_string());
            }
        }
        if !merged.is_empty() {
            last_prompt = Some(merged.join("\n"));
        }
    }

    last_prompt.map(|prompt| truncate_prompt(&prompt))
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── should_skip_prompt / truncate_prompt ──

    #[test]
    fn should_skip_prompt_filters_interrupted_plan_and_short_text() {
        assert!(should_skip_prompt("[Request interrupted by user]"));
        assert!(should_skip_prompt("Implement the following plan: xxx"));
        assert!(should_skip_prompt("abcd")); // len < 5
        assert!(!should_skip_prompt("hello world"));
    }

    #[test]
    fn truncate_prompt_counts_chars_not_bytes() {
        let long_ascii = "a".repeat(250);
        assert_eq!(truncate_prompt(&long_ascii).chars().count(), 200);

        let long_cjk = "测".repeat(250);
        let truncated = truncate_prompt(&long_cjk);
        assert_eq!(truncated.chars().count(), 200);

        assert_eq!(truncate_prompt("short"), "short");
    }

    // ── Claude jsonl 解析 ──

    fn claude_user_line(content: &str) -> String {
        serde_json::json!({"type": "user", "message": {"content": content}}).to_string()
    }

    #[test]
    fn claude_picks_last_valid_user_prompt() {
        let content = format!(
            "{}\n{}\n",
            claude_user_line("first prompt"),
            claude_user_line("second prompt")
        );
        assert_eq!(
            claude_last_prompt(&content),
            Some("second prompt".to_string())
        );
    }

    #[test]
    fn claude_skips_non_user_types_and_data_lines() {
        let assistant =
            serde_json::json!({"type": "assistant", "message": {"content": "assistant text"}})
                .to_string();
        let with_data = serde_json::json!({
            "type": "user",
            "data": {"kind": "hook"},
            "message": {"content": "hook injected text"}
        })
        .to_string();
        let content = format!(
            "{}\n{}\n{}\n",
            claude_user_line("real prompt"),
            assistant,
            with_data
        );
        assert_eq!(
            claude_last_prompt(&content),
            Some("real prompt".to_string())
        );
    }

    /// 后台任务跑完的通知不是用户说的：要跳过它，取真正的上一句。
    #[test]
    fn claude_skips_prompts_not_written_by_the_user() {
        let injected = |kind: &str, text: &str| {
            serde_json::json!({
                "type": "user", "origin": {"kind": kind}, "message": {"content": text}
            })
            .to_string()
        };
        let content = [
            claude_user_line("real prompt"),
            injected("task-notification", "<task-notification>x"),
            injected("kind-from-the-future", "some injected words"),
            claude_user_line("<task-notification>unlabelled"),
        ]
        .join("\n");
        assert_eq!(
            claude_last_prompt(&content),
            Some("real prompt".to_string())
        );
    }

    #[test]
    fn claude_skips_interrupted_and_short_prompts() {
        let content = format!(
            "{}\n{}\n{}\n",
            claude_user_line("usable prompt"),
            claude_user_line("[Request interrupted by user]"),
            claude_user_line("hi")
        );
        assert_eq!(
            claude_last_prompt(&content),
            Some("usable prompt".to_string())
        );
    }

    #[test]
    fn claude_reads_text_item_from_array_content() {
        let line = serde_json::json!({
            "type": "user",
            "message": {"content": [
                {"type": "tool_result", "content": "tool output"},
                {"type": "text", "text": "[Request interrupted by user]"},
                {"type": "text", "text": "array prompt text"}
            ]}
        })
        .to_string();
        assert_eq!(
            claude_last_prompt(&line),
            Some("array prompt text".to_string())
        );
    }

    #[test]
    fn claude_skips_invalid_json_lines() {
        let content = format!(
            "not json at all\n{}\n{{broken\n",
            claude_user_line("valid prompt")
        );
        assert_eq!(
            claude_last_prompt(&content),
            Some("valid prompt".to_string())
        );
    }

    #[test]
    fn claude_truncates_long_prompt_to_200_chars() {
        let long = "x".repeat(300);
        let content = claude_user_line(&long);
        let result = claude_last_prompt(&content).expect("prompt");
        assert_eq!(result.chars().count(), 200);
    }

    #[test]
    fn claude_returns_none_when_no_valid_prompt() {
        assert_eq!(claude_last_prompt(""), None);
        let only_assistant =
            serde_json::json!({"type": "assistant", "message": {"content": "text here"}})
                .to_string();
        assert_eq!(claude_last_prompt(&only_assistant), None);
    }

    // ── Codex jsonl 解析 ──

    fn codex_user_line(texts: &[&str]) -> String {
        let content: Vec<_> = texts
            .iter()
            .map(|text| serde_json::json!({"type": "input_text", "text": text}))
            .collect();
        serde_json::json!({
            "type": "response_item",
            "payload": {"type": "message", "role": "user", "content": content}
        })
        .to_string()
    }

    #[test]
    fn codex_returns_last_user_prompt() {
        let lines = vec![
            codex_user_line(&["first codex prompt"]),
            codex_user_line(&["last codex prompt"]),
        ];
        assert_eq!(
            codex_last_prompt(lines),
            Some("last codex prompt".to_string())
        );
    }

    #[test]
    fn codex_merges_multiple_input_text_items_with_newline() {
        let lines = vec![codex_user_line(&["line one", "line two"])];
        assert_eq!(
            codex_last_prompt(lines),
            Some("line one\nline two".to_string())
        );
    }

    #[test]
    fn codex_skips_non_user_and_non_message_entries() {
        let assistant = serde_json::json!({
            "type": "response_item",
            "payload": {"type": "message", "role": "assistant",
                "content": [{"type": "input_text", "text": "assistant reply"}]}
        })
        .to_string();
        let reasoning = serde_json::json!({
            "type": "response_item",
            "payload": {"type": "reasoning", "role": "user",
                "content": [{"type": "input_text", "text": "reasoning text"}]}
        })
        .to_string();
        let other_type = serde_json::json!({
            "type": "turn_context",
            "payload": {"type": "message", "role": "user",
                "content": [{"type": "input_text", "text": "context text"}]}
        })
        .to_string();
        let lines = vec![
            codex_user_line(&["real codex prompt"]),
            assistant,
            reasoning,
            other_type,
        ];
        assert_eq!(
            codex_last_prompt(lines),
            Some("real codex prompt".to_string())
        );
    }

    #[test]
    fn codex_skips_empty_and_skip_worthy_text_items() {
        let lines = vec![
            codex_user_line(&["kept codex prompt"]),
            codex_user_line(&["   ", "[Request interrupted by user]", "hi"]),
        ];
        assert_eq!(
            codex_last_prompt(lines),
            Some("kept codex prompt".to_string())
        );
    }

    #[test]
    fn codex_skips_invalid_json_and_missing_payload() {
        let no_payload = serde_json::json!({"type": "response_item"}).to_string();
        let lines = vec![
            "garbage line".to_string(),
            no_payload,
            codex_user_line(&["survivor prompt"]),
        ];
        assert_eq!(
            codex_last_prompt(lines),
            Some("survivor prompt".to_string())
        );
    }

    #[test]
    fn codex_truncates_long_prompt_and_returns_none_when_empty() {
        let long = "y".repeat(300);
        let result = codex_last_prompt(vec![codex_user_line(&[&long])]).expect("prompt");
        assert_eq!(result.chars().count(), 200);

        assert_eq!(codex_last_prompt(Vec::<String>::new()), None);
    }
}
