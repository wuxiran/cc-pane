//! 一条 hook 载荷的内容：各 CLI 字段名不同，由 adapter 归一，通用代码只认 [`HookInfo`]。
use serde_json::Value;

/// 字段都可缺：CLI 没带、或该事件不含这一项时为 `None`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookInfo {
    /// 刚提交的 prompt（PromptBefore）。
    pub prompt: Option<String>,
    /// 这条 prompt 在转录里的 id。只有转录同时写明来源（是不是人说的）的 CLI 才给。
    pub prompt_id: Option<String>,
    /// 会话转录文件。
    pub transcript_path: Option<String>,
    /// 这一轮最后的回复（TurnEnd）。
    pub last_reply: Option<String>,
    pub tool_name: Option<String>,
    pub tool_use_id: Option<String>,
    /// 工具在做什么，一行短文（界面显示用）。
    pub tool_summary: Option<String>,
    pub error_type: Option<String>,
}

impl HookInfo {
    /// 补上工具与错误字段：Claude 的命名，Codex 与读 `.claude/` hooks 的 Grok 沿用同一套。
    pub(crate) fn with_claude_style_tool(mut self, payload: &Value) -> Self {
        self.tool_name = text_field(payload, &["tool_name"]);
        self.tool_use_id = text_field(payload, &["tool_use_id"]);
        self.tool_summary = tool_summary(payload);
        self.error_type = text_field(payload, &["error_type"]);
        self
    }
}

fn tool_summary(payload: &Value) -> Option<String> {
    for key in ["tool_summary", "input_summary", "summary"] {
        if let Some(summary) = payload.get(key).and_then(|v| v.as_str()) {
            return trim_tool_summary(summary);
        }
    }

    let input = payload.get("tool_input").or_else(|| payload.get("input"))?;
    if let Some(object) = input.as_object() {
        for key in [
            "file_path",
            "path",
            "command",
            "pattern",
            "url",
            "query",
            "prompt",
            "description",
        ] {
            if let Some(value) = object.get(key).and_then(summary_value_to_string) {
                return trim_tool_summary(&value);
            }
        }
        if let Some((_, value)) = object.iter().next() {
            return summary_value_to_string(value).and_then(|value| trim_tool_summary(&value));
        }
    }

    summary_value_to_string(input).and_then(|value| trim_tool_summary(&value))
}

fn summary_value_to_string(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        Value::Array(_) | Value::Object(_) => serde_json::to_string(value).ok(),
    }
}

fn trim_tool_summary(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(40).collect())
}

/// 按候选字段名依次取第一个非空字符串。
pub(crate) fn text_field(payload: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| payload.get(key)?.as_str())
        .map(str::trim)
        .find(|text| !text.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::HookInfo;
    use crate::CliToolRegistry;
    use serde_json::json;

    fn read(cli: &str, payload: serde_json::Value) -> HookInfo {
        let registry = CliToolRegistry::with_builtin_adapters();
        registry.get(cli).unwrap().decode_hook(&payload)
    }

    #[test]
    fn each_cli_reads_its_own_field_names() {
        let snake = json!({
            "prompt": " 修一下 ", "prompt_id": "p1", "transcript_path": "/t.jsonl",
            "last_assistant_message": "已修好",
        });
        let full = HookInfo {
            prompt: Some("修一下".into()),
            prompt_id: Some("p1".into()),
            transcript_path: Some("/t.jsonl".into()),
            last_reply: Some("已修好".into()),
            ..HookInfo::default()
        };
        assert_eq!(read("claude", snake.clone()), full);
        // 其余 CLI 的转录不写来源，给了 id 只会白等
        let without_id = HookInfo {
            prompt_id: None,
            ..full
        };
        assert_eq!(read("codex", snake.clone()), without_id);
        assert_eq!(read("grok", snake.clone()), without_id);
        assert_eq!(
            read("grok", json!({ "lastAssistantMessage": "done" })).last_reply,
            Some("done".into())
        );
        // 没有声明的 CLI 一律为空，不猜字段名
        assert_eq!(read("gemini", snake), HookInfo::default());
        assert_eq!(
            read("claude", json!({ "last_assistant_message": "  " })),
            HookInfo::default()
        );
    }

    #[test]
    fn tool_fields_are_decoded_by_the_adapter() {
        let payload = json!({
            "tool_name": "Edit", "tool_use_id": "tu-1", "error_type": "rate_limit",
            "tool_input": { "file_path": "/tmp/a-very-long-file-name-that-will-be-trimmed.rs" },
        });
        for cli in ["claude", "codex", "grok"] {
            let info = read(cli, payload.clone());
            assert_eq!(info.tool_name.as_deref(), Some("Edit"), "{cli}");
            assert_eq!(info.tool_use_id.as_deref(), Some("tu-1"));
            assert_eq!(info.error_type.as_deref(), Some("rate_limit"));
            assert_eq!(
                info.tool_summary.as_deref(),
                Some("/tmp/a-very-long-file-name-that-will-be-")
            );
        }
        // 自家插件的字段名是 `tool`
        assert_eq!(
            read("opencode", json!({ "tool": "bash" }))
                .tool_name
                .as_deref(),
            Some("bash")
        );
        assert_eq!(read("gemini", payload), HookInfo::default());
    }
}
