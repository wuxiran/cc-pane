use cc_cli_adapters::{CliToolRegistry, HookInfo};
use cc_panes_core::services::agent_transcript::prompt_origin::{
    find_prompt_origin, is_injected_prompt, PromptOrigin,
};
use cc_panes_core::services::cli_sessions::last_prompt::{should_skip_prompt, truncate_prompt};
use cc_panes_core::services::cli_sessions::{self, LastPromptQuery};
use cc_panes_core::services::LaunchHistoryService;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 布局条气泡的实时推送事件：`{ ptySessionId, prompt }`。
pub const SESSION_LAST_PROMPT_EVENT: &str = "session-last-prompt";

/// 用该会话 CLI 的 adapter 读 hook 载荷。查不到 CLI（普通 shell 里手动跑的）按 Claude 读：
/// CC-Panes 的 hook 装在 `.claude/` 里，这种会话基本就是它。
pub fn read_hook_turn(
    registry: &CliToolRegistry,
    history: &LaunchHistoryService,
    pty_session_id: &str,
    payload: &Value,
) -> HookInfo {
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
        .map(|adapter| adapter.decode_hook(payload))
        .unwrap_or_default()
}

/// 一眼就能认出是 CLI 注入的（后台任务通知等），不用等转录。
pub fn hook_prompt_is_injected(turn: &HookInfo) -> bool {
    turn.prompt.as_deref().is_some_and(is_injected_prompt)
}

/// 提交 prompt 的 hook 里的用户输入。
/// 与转录提取同一套过滤和截断，气泡和侧栏「最后提示」看到的是同一句。
pub fn prompt_from_hook_turn(turn: &HookInfo) -> Option<String> {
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
    pub fn from_hook_turn(turn: &HookInfo) -> Option<Self> {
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

/// 该 CLI 会话里用户最后说的一句话（各 CLI 的读法在 `cli_sessions`）。
pub fn extract_last_prompt(
    cli_tool: &str,
    runtime_kind: Option<&str>,
    wsl_distro: Option<&str>,
    project_path: &str,
    session_id: &str,
) -> Result<Option<String>, String> {
    cli_sessions::extract_last_prompt(
        cli_tool,
        &LastPromptQuery {
            project_path,
            session_id,
            runtime_kind,
            wsl_distro,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── extract_last_prompt 分发 ──

    #[test]
    fn extract_last_prompt_returns_none_for_unknown_cli_tool() {
        let result = extract_last_prompt("gemini", None, None, "C:/proj", "sid");
        assert_eq!(result, Ok(None));
    }

    #[tokio::test]
    async fn probe_waits_for_the_transcript_row_and_trusts_its_label() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("projects").join("p").join("s.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let turn = |id: &str| HookInfo {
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
            PromptOriginProbe::from_hook_turn(&HookInfo::default()),
            None
        );
    }
}

#[cfg(test)]
mod hook_payload_tests {
    use super::{prompt_from_hook_turn, HookInfo};

    fn turn(prompt: impl Into<String>) -> HookInfo {
        HookInfo {
            prompt: Some(prompt.into()),
            ..Default::default()
        }
    }

    #[test]
    fn takes_trimmed_prompt_and_skips_noise() {
        assert_eq!(
            prompt_from_hook_turn(&turn("  把登录页改成扫码  ")).as_deref(),
            Some("把登录页改成扫码")
        );
        assert_eq!(prompt_from_hook_turn(&turn("   ")), None);
        assert_eq!(prompt_from_hook_turn(&turn("hi")), None);
        assert_eq!(prompt_from_hook_turn(&HookInfo::default()), None);
        let long = "字".repeat(300);
        let got = prompt_from_hook_turn(&turn(long)).unwrap();
        assert_eq!(got.chars().count(), 200);
    }
}
