use cc_cli_adapters::{CliToolRegistry, HookTurnInfo};
use cc_panes_core::services::agent_transcript::prompt_origin::{
    find_prompt_origin, is_injected_prompt, labelled_origin, PromptOrigin,
};
use cc_panes_core::services::LaunchHistoryService;
use cc_panes_core::utils::is_claude_project_match;
use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn should_skip_prompt(text: &str) -> bool {
    text.starts_with("[Request interrupted")
        || text.starts_with("Implement the following plan")
        || text.len() < 5
        || is_injected_prompt(text)
}

fn truncate_prompt(text: &str) -> String {
    text.chars().take(200).collect()
}

/// 布局条气泡的实时推送事件：`{ ptySessionId, prompt }`。
pub const SESSION_LAST_PROMPT_EVENT: &str = "session-last-prompt";

/// 用该会话 CLI 的 adapter 读 hook 载荷。查不到 CLI（普通 shell 里手动跑的）按 Claude 读：
/// CC-Panes 的 hook 装在 `.claude/` 里，这种会话基本就是它。
pub fn read_hook_turn(
    registry: &CliToolRegistry,
    history: &LaunchHistoryService,
    pty_session_id: &str,
    payload: &Value,
) -> HookTurnInfo {
    let cli_tool = match history.find_by_pty_session_id(pty_session_id) {
        Ok(record) => record.map(|record| record.cli_tool),
        Err(error) => {
            tracing::debug!(pty_session_id, %error, "hook turn: cli lookup failed");
            None
        }
    };
    cli_tool
        .and_then(|cli_tool| registry.get(&cli_tool))
        .or_else(|| registry.get("claude"))
        .map(|adapter| adapter.hook_turn_info(payload))
        .unwrap_or_default()
}

/// 一眼就能认出是 CLI 注入的（后台任务通知等），不用等转录。
pub fn hook_prompt_is_injected(turn: &HookTurnInfo) -> bool {
    turn.prompt.as_deref().is_some_and(is_injected_prompt)
}

/// 提交 prompt 的 hook 里的用户输入。
/// 与转录提取同一套过滤和截断，气泡和侧栏「最后提示」看到的是同一句。
pub fn prompt_from_hook_turn(turn: &HookTurnInfo) -> Option<String> {
    let text = turn.prompt.as_deref()?.trim();
    if text.is_empty() || should_skip_prompt(text) {
        return None;
    }
    Some(truncate_prompt(text))
}

/// 等转录落盘的间隔与上限（实测 50–160ms 写到）。
const ORIGIN_POLL_INTERVAL: Duration = Duration::from_millis(50);
const ORIGIN_WAIT: Duration = Duration::from_secs(2);

/// 去转录里核对「这句是不是人说的」所需的线索；在 hook 处理时取，此刻转录还没写到这一条。
#[derive(Debug, Clone, PartialEq)]
pub struct PromptOriginProbe {
    path: PathBuf,
    offset: u64,
    prompt_id: String,
}

impl PromptOriginProbe {
    /// 没有 prompt id（Grok、旧版 Claude）或转录不在本机可读位置（WSL / SSH）时返回 `None`。
    pub fn from_hook_turn(turn: &HookTurnInfo) -> Option<Self> {
        let prompt_id = turn.prompt_id.clone()?;
        let path = PathBuf::from(turn.transcript_path.as_deref()?);
        let offset = match fs::metadata(&path) {
            Ok(meta) => meta.len(),
            // 新会话的第一句：文件要等这句写入时才建，目录也可能还没有。
            Err(_) if is_local_claude_dir(&path) => 0,
            Err(_) => return None,
        };
        Some(Self {
            path,
            offset,
            prompt_id,
        })
    }

    /// 等到转录写出这条 prompt 为止。等不到按人说的算（文本名单在取 prompt 时已经筛过一遍）。
    pub async fn is_human(self) -> bool {
        let deadline = tokio::time::Instant::now() + ORIGIN_WAIT;
        let mut read_len = self.offset;
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(ORIGIN_POLL_INTERVAL).await;
            let len = fs::metadata(&self.path).map_or(0, |meta| meta.len());
            if len <= read_len {
                continue;
            }
            read_len = len;
            let probe = self.clone();
            let found = tokio::task::spawn_blocking(move || {
                find_prompt_origin(&probe.path, probe.offset, &probe.prompt_id)
            })
            .await;
            if let Ok(Some(origin)) = found {
                return origin == PromptOrigin::Human;
            }
        }
        true
    }
}

/// `<配置目录>/projects/<项目>/<会话>.jsonl`：projects 目录在本机存在就算。
fn is_local_claude_dir(transcript: &Path) -> bool {
    transcript
        .ancestors()
        .nth(2)
        .is_some_and(|projects| projects.is_dir())
}

pub fn extract_last_prompt(
    cli_tool: &str,
    runtime_kind: Option<&str>,
    wsl_distro: Option<&str>,
    project_path: &str,
    session_id: &str,
) -> Result<Option<String>, String> {
    match cli_tool {
        "claude" => extract_claude_last_prompt(project_path, session_id),
        "codex" => extract_codex_last_prompt(runtime_kind, wsl_distro, session_id),
        _ => Ok(None),
    }
}

pub fn extract_claude_last_prompt(
    project_path: &str,
    session_id: &str,
) -> Result<Option<String>, String> {
    let home = dirs::home_dir().ok_or("Failed to get user home directory".to_string())?;
    let claude_projects = home.join(".claude").join("projects");
    if !claude_projects.exists() {
        return Ok(None);
    }

    let entries = fs::read_dir(&claude_projects).map_err(|e| e.to_string())?;
    let mut session_file = None;

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let dir_name = match path.file_name() {
            Some(name) => name.to_string_lossy().to_string(),
            None => continue,
        };
        if is_claude_project_match(&dir_name, project_path) {
            let candidate = path.join(format!("{}.jsonl", session_id));
            if candidate.exists() {
                session_file = Some(candidate);
                break;
            }
        }
    }

    let session_file = match session_file {
        Some(file) => file,
        None => return Ok(None),
    };

    let content = fs::read_to_string(&session_file).map_err(|e| e.to_string())?;
    Ok(extract_claude_prompt_from_content(&content))
}

/// 从 Claude session jsonl 内容中提取最后一条有效用户 prompt（纯函数，便于测试）
fn extract_claude_prompt_from_content(content: &str) -> Option<String> {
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

pub fn extract_codex_last_prompt(
    runtime_kind: Option<&str>,
    wsl_distro: Option<&str>,
    session_id: &str,
) -> Result<Option<String>, String> {
    let sessions = if runtime_kind == Some("wsl") {
        cc_panes_core::services::codex_session_service::list_all_wsl_sessions(500, wsl_distro)?
    } else {
        cc_panes_core::services::codex_session_service::list_all_sessions(500)?
    };
    let file_path = match sessions
        .into_iter()
        .find(|session| session.id == session_id)
    {
        Some(session) => PathBuf::from(session.file_path),
        None => return Ok(None),
    };

    let file = File::open(&file_path).map_err(|e| e.to_string())?;
    let reader = BufReader::new(file);
    // 流式传入，避免把整个 JSONL（长会话可达数十 MB）驻留内存
    Ok(extract_codex_prompt_from_lines(
        reader.lines().map_while(Result::ok),
    ))
}

/// 从 Codex session jsonl 行中提取最后一条有效用户 prompt（纯函数，便于测试）
fn extract_codex_prompt_from_lines<I>(lines: I) -> Option<String>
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

    // ── extract_last_prompt 分发 ──

    #[test]
    fn extract_last_prompt_returns_none_for_unknown_cli_tool() {
        let result = extract_last_prompt("gemini", None, None, "C:/proj", "sid");
        assert_eq!(result, Ok(None));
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
            extract_claude_prompt_from_content(&content),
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
            extract_claude_prompt_from_content(&content),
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
            extract_claude_prompt_from_content(&content),
            Some("real prompt".to_string())
        );
    }

    #[tokio::test]
    async fn probe_waits_for_the_transcript_row_and_trusts_its_label() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("projects").join("p").join("s.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let turn = |id: &str| HookTurnInfo {
            prompt_id: Some(id.to_string()),
            transcript_path: Some(path.to_string_lossy().into_owned()),
            ..Default::default()
        };
        for (id, kind, human) in [("a", "human", true), ("b", "from-the-future", false)] {
            let probe = PromptOriginProbe::from_hook_turn(&turn(id)).unwrap();
            let waiting = tokio::spawn(probe.is_human());
            tokio::time::sleep(Duration::from_millis(80)).await;
            let row = serde_json::json!({
                "type": "user", "promptId": id, "origin": {"kind": kind},
                "message": {"content": "words"}
            });
            let mut content = std::fs::read_to_string(&path).unwrap_or_default();
            content.push_str(&format!("{row}\n"));
            std::fs::write(&path, content).unwrap();
            assert_eq!(waiting.await.unwrap(), human, "{kind}");
        }
        // 没有线索就不等
        assert_eq!(
            PromptOriginProbe::from_hook_turn(&HookTurnInfo::default()),
            None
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
            extract_claude_prompt_from_content(&content),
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
            extract_claude_prompt_from_content(&line),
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
            extract_claude_prompt_from_content(&content),
            Some("valid prompt".to_string())
        );
    }

    #[test]
    fn claude_truncates_long_prompt_to_200_chars() {
        let long = "x".repeat(300);
        let content = claude_user_line(&long);
        let result = extract_claude_prompt_from_content(&content).expect("prompt");
        assert_eq!(result.chars().count(), 200);
    }

    #[test]
    fn claude_returns_none_when_no_valid_prompt() {
        assert_eq!(extract_claude_prompt_from_content(""), None);
        let only_assistant =
            serde_json::json!({"type": "assistant", "message": {"content": "text here"}})
                .to_string();
        assert_eq!(extract_claude_prompt_from_content(&only_assistant), None);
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
            extract_codex_prompt_from_lines(lines),
            Some("last codex prompt".to_string())
        );
    }

    #[test]
    fn codex_merges_multiple_input_text_items_with_newline() {
        let lines = vec![codex_user_line(&["line one", "line two"])];
        assert_eq!(
            extract_codex_prompt_from_lines(lines),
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
            extract_codex_prompt_from_lines(lines),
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
            extract_codex_prompt_from_lines(lines),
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
            extract_codex_prompt_from_lines(lines),
            Some("survivor prompt".to_string())
        );
    }

    #[test]
    fn codex_truncates_long_prompt_and_returns_none_when_empty() {
        let long = "y".repeat(300);
        let result =
            extract_codex_prompt_from_lines(vec![codex_user_line(&[&long])]).expect("prompt");
        assert_eq!(result.chars().count(), 200);

        assert_eq!(extract_codex_prompt_from_lines(Vec::<String>::new()), None);
    }
}

#[cfg(test)]
mod hook_payload_tests {
    use super::{prompt_from_hook_turn, HookTurnInfo};

    fn turn(prompt: impl Into<String>) -> HookTurnInfo {
        HookTurnInfo {
            prompt: Some(prompt.into()),
            ..Default::default()
        }
    }
    use serde_json::json;

    #[test]
    fn takes_trimmed_prompt_and_skips_noise() {
        assert_eq!(
            prompt_from_hook_turn(&turn("  把登录页改成扫码  ")).as_deref(),
            Some("把登录页改成扫码")
        );
        assert_eq!(prompt_from_hook_turn(&turn("   ")), None);
        assert_eq!(prompt_from_hook_turn(&turn("hi")), None);
        assert_eq!(prompt_from_hook_turn(&HookTurnInfo::default()), None);
        let long = "字".repeat(300);
        let got = prompt_from_hook_turn(&turn(long)).unwrap();
        assert_eq!(got.chars().count(), 200);
    }
}
