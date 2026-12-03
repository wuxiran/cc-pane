//! 「同一个 CLI 对话只跑一份」的服务端判据。
//!
//! 续接（`--resume <id>`）一个还有 PTY 在跑的对话，会得到两个各自往下聊的终端：
//! 同一份对话记录被两个进程交替追加，内容分叉。客户端（手机 / 网页 / 桌面）各有
//! 自己的「先看有没有活的」检查，但它们看到的活会话列表口径不一（手机只认得布局里的
//! 和最近 5 分钟有动静的孤儿），所以最终裁决必须在创建 PTY 的地方做。
//!
//! 判据：启动记录里 `cli_tool` 相同、`resume_session_id`（或捕获到的 CLI 会话 id）
//! 等于这次的 resume id、且绑定的 PTY 仍未退出 → 复用那个 PTY，不再新建。
//! 同一 resume id 的并发请求由进程内的按键互斥串行化（检查 + 创建 + 绑定在同一把锁里）。

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use crate::models::CreateSessionRequest;
use crate::repository::LaunchRecord;
use crate::services::terminal_service::{SessionStatus, SessionStatusInfo};
use crate::services::{LaunchHistoryService, TerminalBackend};
use crate::utils::AppResult;

/// 一个对话最多看这么多条启动记录（续接次数远小于此）。
const RECORD_SCAN_LIMIT: usize = 50;

/// 这次创建是否要做「已有活 PTY 就复用」检查；要做时返回 `(cli_tool, resume_id)`。
///
/// 不做的情况：没有 resume id、纯终端、带 `expected_saved_session_id`（桌面恢复布局，
/// 自有重连逻辑）、带 `forkSessionId`（分叉本来就要新开一份）。
pub fn resume_dedupe_key(request: &CreateSessionRequest) -> Option<(String, String)> {
    let resume_id = request.resume_id.as_deref()?.trim();
    if resume_id.is_empty() || request.expected_saved_session_id.is_some() {
        return None;
    }
    if request
        .adapter_options
        .as_ref()
        .is_some_and(|options| options.contains_key("forkSessionId"))
    {
        return None;
    }
    let cli_tool = request.effective_cli_tool();
    if cli_tool.as_id() == "none" {
        return None;
    }
    Some((cli_tool.as_id().to_string(), resume_id.to_string()))
}

/// 纯函数：在**这个对话的**启动记录（已按 resume id / 捕获的 CLI 会话 id 查出）
/// + 活会话状态里找还活着的 PTY。多个都活着时取最近有动静的那个。
pub fn select_live_session_for_resume(
    statuses: &[SessionStatusInfo],
    records: &[LaunchRecord],
    cli_tool: &str,
) -> Option<String> {
    let alive: HashMap<&str, &SessionStatusInfo> = statuses
        .iter()
        .filter(|info| info.status != SessionStatus::Exited)
        .map(|info| (info.session_id.as_str(), info))
        .collect();
    records
        .iter()
        .filter(|record| record.cli_tool.eq_ignore_ascii_case(cli_tool))
        .filter(|record| record.launch_status.as_deref() != Some("failed"))
        .filter_map(|record| record.pty_session_id.as_deref())
        .filter_map(|pty| alive.get(pty).copied())
        .max_by_key(|info| info.last_output_at.max(info.updated_at))
        .map(|info| info.session_id.clone())
}

/// 查库 + 查活会话：这个对话还有 PTY 在跑就返回它的 session id。
pub fn find_live_session_for_resume(
    backend: &dyn TerminalBackend,
    history: &LaunchHistoryService,
    cli_tool: &str,
    resume_id: &str,
) -> AppResult<Option<String>> {
    let records = history.list_by_resume_session_id(resume_id, RECORD_SCAN_LIMIT)?;
    if records.iter().all(|record| record.pty_session_id.is_none()) {
        return Ok(None);
    }
    let statuses = backend.get_all_status()?;
    Ok(select_live_session_for_resume(
        &statuses, &records, cli_tool,
    ))
}

type KeyedLock = Arc<tokio::sync::Mutex<()>>;

static RESUME_LAUNCH_LOCKS: LazyLock<Mutex<HashMap<String, KeyedLock>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 同一 `(cli_tool, resume_id)` 的创建互斥锁。调用方在「检查 → 创建 → 绑定启动记录」
/// 全程持有 `lock().await` 的守卫，第二个请求进来时就能看到第一个刚建好的 PTY。
pub fn resume_launch_lock(cli_tool: &str, resume_id: &str) -> KeyedLock {
    let key = format!("{}|{}", cli_tool.to_ascii_lowercase(), resume_id);
    let mut locks = RESUME_LAUNCH_LOCKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // 没人持有的旧锁顺手清掉，表不会无限长
    locks.retain(|_, lock| Arc::strong_count(lock) > 1);
    locks.entry(key).or_default().clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::CliTool;
    use serde_json::json;

    fn status(id: &str, status: &str, last_output_at: u64) -> SessionStatusInfo {
        serde_json::from_value(json!({
            "sessionId": id,
            "status": status,
            "lastOutputAt": last_output_at,
            "updatedAt": last_output_at,
        }))
        .expect("status json")
    }

    fn record(pty: Option<&str>, cli: &str, resume: &str) -> LaunchRecord {
        serde_json::from_value(json!({
            "id": 1,
            "projectId": "launch-x",
            "projectName": "p",
            "projectPath": "/p",
            "launchedAt": "2026-12-03T00:00:00Z",
            "ptySessionId": pty,
            "resumeSessionId": resume,
            "cliTool": cli,
            "runtimeKind": "local",
        }))
        .expect("record json")
    }

    #[test]
    fn finds_tabless_live_pty_for_same_conversation() {
        let statuses = vec![status("pty-old", "idle", 10), status("other", "idle", 99)];
        let records = vec![record(Some("pty-old"), "claude", "conv")];
        assert_eq!(
            select_live_session_for_resume(&statuses, &records, "claude"),
            Some("pty-old".to_string())
        );
    }

    #[test]
    fn ignores_exited_other_cli_and_unbound_records() {
        let statuses = vec![
            status("dead", "exited", 50),
            status("codex-pty", "idle", 60),
        ];
        let records = vec![
            record(Some("dead"), "claude", "conv"),
            record(Some("codex-pty"), "codex", "conv"),
            record(None, "claude", "conv"),
        ];
        assert_eq!(
            select_live_session_for_resume(&statuses, &records, "claude"),
            None
        );
    }

    #[test]
    fn prefers_most_recently_active_when_several_are_alive() {
        let statuses = vec![status("a", "idle", 10), status("b", "thinking", 20)];
        let records = vec![
            record(Some("a"), "claude", "conv"),
            record(Some("b"), "claude", "conv"),
        ];
        assert_eq!(
            select_live_session_for_resume(&statuses, &records, "claude"),
            Some("b".to_string())
        );
    }

    fn request(resume: Option<&str>) -> CreateSessionRequest {
        serde_json::from_value(json!({
            "projectPath": "/p",
            "cols": 80,
            "rows": 24,
            "cliTool": "claude",
            "resumeId": resume,
        }))
        .expect("request json")
    }

    #[test]
    fn dedupe_key_only_for_plain_cli_resumes() {
        assert_eq!(
            resume_dedupe_key(&request(Some(" conv "))),
            Some(("claude".to_string(), "conv".to_string()))
        );
        assert_eq!(resume_dedupe_key(&request(None)), None);
        assert_eq!(resume_dedupe_key(&request(Some("  "))), None);

        let mut restore = request(Some("conv"));
        restore.expected_saved_session_id = Some("pty".into());
        assert_eq!(resume_dedupe_key(&restore), None);

        let mut fork = request(Some("conv"));
        fork.adapter_options = Some(HashMap::from([(
            "forkSessionId".to_string(),
            json!("conv"),
        )]));
        assert_eq!(resume_dedupe_key(&fork), None);

        let mut shell = request(Some("conv"));
        shell.cli_tool = CliTool::None;
        assert_eq!(resume_dedupe_key(&shell), None);
    }

    #[tokio::test]
    async fn same_conversation_requests_are_serialized() {
        let first = resume_launch_lock("claude", "conv-lock");
        let guard = first.lock().await;
        let second = resume_launch_lock("CLAUDE", "conv-lock");
        assert!(Arc::ptr_eq(&first, &second));
        assert!(second.try_lock().is_err());
        drop(guard);
        assert!(second.try_lock().is_ok());
        let other = resume_launch_lock("claude", "another");
        assert!(!Arc::ptr_eq(&first, &other));
    }
}
