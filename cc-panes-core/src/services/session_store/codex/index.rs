//! Codex 的会话索引：扫描根、整文件解析，以及 Codex 应用给会话起的名字。

use super::super::jsonl::{content_text, for_each_json, is_jsonl, last_summary, truncate_text};
use super::super::IndexSource;
use super::CodexStore;
use crate::models::ParsedSessionTranscript;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

impl IndexSource for CodexStore {
    fn local_root(&self, home: &Path) -> PathBuf {
        std::env::var_os("CODEX_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex"))
            .join("sessions")
    }

    fn wsl_root(&self, distro: &str, user: &str) -> Option<PathBuf> {
        Some(PathBuf::from(format!(
            r"\\wsl$\{distro}\home\{user}\.codex\sessions"
        )))
    }

    fn account_root(&self, account_dir: &Path) -> Option<PathBuf> {
        Some(account_dir.join("sessions"))
    }

    /// `<home>/sessions/YYYY/MM/DD/rollout-*.jsonl` → `<home>/sessions`
    fn root_of_transcript(&self, path: &Path) -> Option<PathBuf> {
        if !is_jsonl(path) || !path.file_name()?.to_str()?.starts_with("rollout-") {
            return None;
        }
        path.ancestors()
            .skip(1)
            .find(|dir| dir.file_name().and_then(|name| name.to_str()) == Some("sessions"))
            .map(Path::to_path_buf)
    }

    fn parse(&self, path: &Path) -> Result<ParsedSessionTranscript, String> {
        let mut head = TranscriptHead::default();
        let bytes_read = for_each_json(path, |json| head.observe(json))?;
        if head.session_id.is_empty() {
            return Err("Session id is missing from transcript".to_string());
        }
        let (last_summary, tail_bytes) = last_summary(path, summary_of)?;
        Ok(ParsedSessionTranscript {
            session_id: head.session_id,
            cwd: head.cwd,
            header_timestamp: None,
            first_prompt: head.first_prompt,
            title: String::new(),
            last_summary,
            message_count: head.message_count,
            bytes_read: bytes_read + tail_bytes,
        })
    }

    /// Codex 应用（桌面 / VS Code）起的会话名：`<home>/session_index.jsonl` 每行
    /// `{id, thread_name}`，后写覆盖先写。
    fn titles(&self, root: &Path) -> HashMap<String, String> {
        let Some(index) = root.parent().map(|home| home.join("session_index.jsonl")) else {
            return HashMap::new();
        };
        let Ok(text) = fs::read_to_string(index) else {
            return HashMap::new();
        };
        parse_codex_thread_names(&text)
    }
}

#[derive(Default)]
struct TranscriptHead {
    session_id: String,
    cwd: String,
    first_prompt: String,
    message_count: u64,
}

impl TranscriptHead {
    fn observe(&mut self, json: &Value) {
        let Some(payload) = json.get("payload") else {
            return;
        };
        if json.get("type").and_then(Value::as_str) == Some("session_meta") {
            let text = |key: &str| {
                payload
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            self.session_id = text("id");
            self.cwd = text("cwd");
            return;
        }
        if !is_message(json, payload) {
            return;
        }
        self.message_count += 1;
        if payload.get("role").and_then(Value::as_str) == Some("user")
            && self.first_prompt.is_empty()
        {
            if let Some(text) = message_text(payload).filter(|text| !skip_codex_prompt(text)) {
                self.first_prompt = truncate_text(&text);
            }
        }
    }
}

fn is_message(json: &Value, payload: &Value) -> bool {
    json.get("type").and_then(Value::as_str) == Some("response_item")
        && payload.get("type").and_then(Value::as_str) == Some("message")
}

fn message_text(payload: &Value) -> Option<String> {
    content_text(payload.get("content")?)
}

fn summary_of(json: &Value) -> Option<String> {
    let payload = json.get("payload")?;
    let from_conversation = matches!(
        payload.get("role").and_then(Value::as_str),
        Some("user" | "assistant")
    );
    (is_message(json, payload) && from_conversation)
        .then(|| message_text(payload))
        .flatten()
}

fn skip_codex_prompt(text: &str) -> bool {
    let text = text.trim();
    text.chars().count() < 3
        || text == "继续"
        || text.eq_ignore_ascii_case("continue")
        || text.starts_with("# AGENTS.md instructions")
        || text.contains("<environment_context>")
}

fn parse_codex_thread_names(text: &str) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for line in text.lines() {
        let Ok(json) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let id = json.get("id").and_then(Value::as_str);
        let name = json
            .get("thread_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty());
        if let (Some(id), Some(name)) = (id, name) {
            names.insert(id.to_string(), name.to_string());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codex_root_is_the_sessions_dir() {
        let root = CodexStore.root_of_transcript(Path::new(
            "/u/.codex/sessions/2026/11/20/rollout-2026-11-20T01-02-03-abc.jsonl",
        ));
        assert_eq!(root.as_deref(), Some(Path::new("/u/.codex/sessions")));
    }

    #[test]
    fn unrelated_paths_are_ignored() {
        for path in [
            "/tmp/a/b/c.jsonl",
            "/u/.codex/sessions/2026/abc.jsonl",
            "/u/.codex/sessions/2026/rollout-abc.json",
            "/u/elsewhere/rollout-abc.jsonl",
        ] {
            assert!(CodexStore.root_of_transcript(Path::new(path)).is_none());
        }
    }

    #[test]
    fn wsl_root_is_a_unc_path() {
        assert_eq!(
            IndexSource::wsl_root(&CodexStore, "Ubuntu", "me"),
            Some(PathBuf::from(r"\\wsl$\Ubuntu\home\me\.codex\sessions"))
        );
    }

    #[test]
    fn codex_thread_names_last_write_wins() {
        let names = parse_codex_thread_names(
            "{\"id\":\"a\",\"thread_name\":\"old\"}\n{\"id\":\"a\",\"thread_name\":\"起草委托书\"}\n{\"id\":\"b\",\"thread_name\":\"\"}\nnot json\n",
        );
        assert_eq!(names.get("a").map(String::as_str), Some("起草委托书"));
        assert!(!names.contains_key("b"));
    }

    fn message(role: &str, text: &str) -> Value {
        json!({
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": role,
                "content": [{"type": "input_text", "text": text}],
            },
        })
    }

    #[test]
    fn parse_skips_injected_prompts_and_counts_both_passes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("rollout.jsonl");
        let lines = [
            json!({"type": "session_meta", "payload": {"id": "abc", "cwd": "/w"}}),
            message("user", "<environment_context>x</environment_context>"),
            message("user", "修一下登录"),
            message("assistant", "修好了"),
            message("developer", "ignored"),
        ]
        .map(|line| format!("{line}\n"))
        .concat();
        fs::write(&path, &lines).unwrap();

        let parsed = CodexStore.parse(&path).unwrap();
        assert_eq!(parsed.session_id, "abc");
        assert_eq!(parsed.cwd, "/w");
        assert_eq!(parsed.first_prompt, "修一下登录");
        assert_eq!(parsed.last_summary, "修好了");
        assert_eq!(parsed.title, "");
        assert_eq!(parsed.message_count, 4);
        assert_eq!(parsed.bytes_read, 2 * lines.len() as u64);
    }

    #[test]
    fn parse_requires_a_session_id() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("rollout.jsonl");
        fs::write(&path, format!("{}\n", message("user", "hello"))).unwrap();
        assert_eq!(
            CodexStore.parse(&path).unwrap_err(),
            "Session id is missing from transcript"
        );
    }
}
