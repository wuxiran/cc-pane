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

/// CC-Panes 自己写进终端 / 对话的消息的固定开头：worker 上报与提醒、leader 指令、别的标签发来的消息。
/// CLI 把它们当用户输入收下，但不是用户说的。
const APP_MESSAGE_PREFIXES: &[&str] = &[
    "[worker-report]",
    "[worker-alert]",
    "[leader-directive]",
    "[来自 ",
    "[CC-Panes 通知]",
];

/// CC-Panes 代发的消息，不能当成「用户最后说的话」。
pub fn is_app_message(text: &str) -> bool {
    let text = text.trim_start();
    APP_MESSAGE_PREFIXES
        .iter()
        .any(|prefix| text.starts_with(prefix))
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
#[path = "last_prompt_tests.rs"]
mod tests;
