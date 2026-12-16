//! hook 载荷里「一轮对话」的内容：各 CLI 字段名不同，由 adapter 归一，通用代码只认 [`HookTurnInfo`]。
use serde_json::Value;

/// 字段都可缺：CLI 没带、或该事件不含这一项时为 `None`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookTurnInfo {
    /// 刚提交的 prompt（PromptBefore）。
    pub prompt: Option<String>,
    /// 这条 prompt 在转录里的 id。只有转录同时写明来源（是不是人说的）的 CLI 才给。
    pub prompt_id: Option<String>,
    /// 会话转录文件。
    pub transcript_path: Option<String>,
    /// 这一轮最后的回复（TurnEnd）。
    pub last_reply: Option<String>,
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
    use super::HookTurnInfo;
    use crate::CliToolRegistry;
    use serde_json::json;

    fn read(cli: &str, payload: serde_json::Value) -> HookTurnInfo {
        let registry = CliToolRegistry::with_builtin_adapters();
        registry.get(cli).unwrap().hook_turn_info(&payload)
    }

    #[test]
    fn each_cli_reads_its_own_field_names() {
        let snake = json!({
            "prompt": " 修一下 ", "prompt_id": "p1", "transcript_path": "/t.jsonl",
            "last_assistant_message": "已修好",
        });
        let full = HookTurnInfo {
            prompt: Some("修一下".into()),
            prompt_id: Some("p1".into()),
            transcript_path: Some("/t.jsonl".into()),
            last_reply: Some("已修好".into()),
        };
        assert_eq!(read("claude", snake.clone()), full);
        // 其余 CLI 的转录不写来源，给了 id 只会白等
        let without_id = HookTurnInfo {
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
        assert_eq!(read("gemini", snake), HookTurnInfo::default());
        assert_eq!(
            read("claude", json!({ "last_assistant_message": "  " })),
            HookTurnInfo::default()
        );
    }
}
