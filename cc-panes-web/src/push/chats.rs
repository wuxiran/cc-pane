//! Agent（ACP）对话的推送：定时拉桌面 app 的 `GET /acp/chats`，比对相邻两次快照产出事件。
//!
//! 对话不是终端会话，`get_all_status()` 里没有它们。规则（时长常量与 `watcher` 共用）：
//! - 待处理总数（审批 + 提问）变多 → 等你处理；不变 / 变少不报。不套 `REPEAT_WINDOW`：
//!   一轮里接连来的每个审批都要人处理，刷屏由每台手机的冷却合并兜住；
//! - generating → ready 且这一轮不短于 `MIN_TURN` → 做完；
//! - → failed / exited → 出错 / 退出。
//!
//! 第一次见到的对话只记基线。从列表里消失不算退出（标签页关闭、或桌面 app 一时没应答），
//! 记录留 `MAX_GAP`：短暂缺席后接着比对，超过就重新记基线。
//!
//! 拉取在单独的任务里，桌面 app 不在 / 太旧 / 超时都只是这一轮没有快照，不拖慢终端推送。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cc_panes_core::services::acp_engine;
use cc_panes_core::utils::AppPaths;
use serde::Deserialize;
use tokio::sync::mpsc;

use super::policy::{Candidate, CandidateKind, ChatRef};
use super::watcher::{PushEventKind, MAX_GAP, MIN_TURN, REPEAT_WINDOW};
use super::{notification_title, PushHub, POLL_INTERVAL};
use crate::routes::acp::AcpHost;

/// 要比 daemon 合并桌面列表时的 2 秒等待长，否则桌面一慢就整轮拿不到。
const FETCH_TIMEOUT: Duration = Duration::from_secs(4);

/// `GET /acp/chats` 的一行（只取推送要用的；旧版桌面 app 没有 `pendingQuestions`）。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatRow {
    pub chat_id: String,
    pub engine_id: String,
    pub cwd: String,
    pub title: Option<String>,
    pub acp_session_id: Option<String>,
    pub status: String,
    pub pending_permissions: usize,
    pub pending_questions: usize,
}

impl ChatRow {
    fn pending(&self) -> usize {
        self.pending_permissions + self.pending_questions
    }

    fn ended(&self) -> Option<PushEventKind> {
        match self.status.as_str() {
            "failed" => Some(PushEventKind::Failed),
            "exited" => Some(PushEventKind::Exited(None)),
            _ => None,
        }
    }
}

#[derive(Debug)]
struct Tracked {
    ended: bool,
    pending: usize,
    generating_since: Option<Instant>,
    last_notified: Option<Instant>,
    last_seen: Instant,
}

#[derive(Debug, Default)]
pub struct ChatTracker {
    chats: HashMap<String, Tracked>,
}

impl ChatTracker {
    /// 喂一次成功拉到的列表，返回应提醒的对话。拉取失败的轮次不要调用。
    pub fn observe<'a>(
        &mut self,
        now: Instant,
        rows: &'a [ChatRow],
    ) -> Vec<(&'a ChatRow, PushEventKind)> {
        self.chats
            .retain(|_, tracked| now.duration_since(tracked.last_seen) <= MAX_GAP);
        let mut events = Vec::new();
        for row in rows {
            let generating = row.status == "generating";
            let ended = row.ended();
            let Some(tracked) = self.chats.get_mut(&row.chat_id) else {
                self.chats.insert(
                    row.chat_id.clone(),
                    Tracked {
                        ended: ended.is_some(),
                        pending: row.pending(),
                        generating_since: generating.then_some(now),
                        last_notified: None,
                        last_seen: now,
                    },
                );
                continue;
            };
            tracked.last_seen = now;
            let had_ended = std::mem::replace(&mut tracked.ended, ended.is_some());
            let had_pending = std::mem::replace(&mut tracked.pending, row.pending());
            let turn_started = tracked.generating_since;
            tracked.generating_since = generating.then(|| turn_started.unwrap_or(now));

            let kind = if let Some(kind) = ended {
                if had_ended {
                    continue;
                }
                kind
            } else if row.pending() > had_pending {
                if row.pending_permissions > 0 {
                    PushEventKind::NeedsApproval
                } else {
                    PushEventKind::NeedsAnswer
                }
            } else if row.status == "ready"
                && turn_started.is_some_and(|at| now.duration_since(at) >= MIN_TURN)
                && tracked
                    .last_notified
                    .is_none_or(|at| now.duration_since(at) >= REPEAT_WINDOW)
            {
                PushEventKind::TurnFinished
            } else {
                continue;
            };
            tracked.last_notified = Some(now);
            events.push((row, kind));
        }
        events
    }
}

/// 对话事件 → 候选推送（不经 `policy::route`：对话不是编排 worker 的 PTY）。
pub fn candidate(row: &ChatRow, kind: PushEventKind, engine_label: &str) -> Candidate {
    let title = row.title.as_deref().map(str::trim).unwrap_or_default();
    // cwd 可能是另一种系统上的路径（SSH / WSL），两种分隔符都认
    let folder = row
        .cwd
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or_default();
    let name = if title.is_empty() { folder } else { title };
    Candidate {
        session_id: row.chat_id.clone(),
        kind: CandidateKind::Own(kind),
        chat: Some(ChatRef {
            engine_id: row.engine_id.clone(),
            acp_session_id: row.acp_session_id.clone(),
            title: notification_title(Some(name), Some(engine_label)),
        }),
    }
}

/// 引擎展示名；清单里没有就用 id。
pub fn engine_label(app_paths: &AppPaths, engine_id: &str) -> String {
    acp_engine::engine_spec(app_paths, engine_id)
        .map(|engine| engine.label)
        .unwrap_or_else(|_| engine_id.to_string())
}

/// 起拉取任务。没有登记的手机时不拉。
pub fn spawn_poller(
    hub: Arc<PushHub>,
    host: Arc<AcpHost>,
) -> mpsc::Receiver<(Instant, Vec<ChatRow>)> {
    let (tx, rx) = mpsc::channel(1);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(POLL_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            if hub.store.list().is_empty() {
                continue;
            }
            match host
                .get_json::<Vec<ChatRow>>("/acp/chats", FETCH_TIMEOUT)
                .await
            {
                Ok(rows) => {
                    if tx.send((Instant::now(), rows)).await.is_err() {
                        break;
                    }
                }
                Err(error) => tracing::debug!(%error, "push watcher: chat poll skipped"),
            }
        }
    });
    rx
}

#[cfg(test)]
#[path = "chats_tests.rs"]
mod tests;
