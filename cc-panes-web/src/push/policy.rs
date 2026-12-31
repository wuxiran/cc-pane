//! 推送策略（纯逻辑，便于单测）：哪些事件推给哪台手机、推多频繁。
//!
//! 桌面上同时跑几十个会话（大量编排 worker）时，逐会话「做完 / 等输入」全推会把手机刷屏。规则：
//!
//! 1. **编排 worker 不单独推**：worker 等输入 / 出错冒泡到它的 master，合成一条
//!    「编排 · X：N 个 worker 等你处理」；worker 做完 / 正常退出不推（master 自己会汇报）。
//! 2. **范围**（手机经 `/api/push/watch` 上报的 `PushWatch`）：
//!    - `watched`（默认）：手机最近打开 / 启动过的会话、收藏的对话（resume id）、编排 master；
//!    - `all`：除 worker 外全部会话；
//!    - 单个会话可在手机上关掉「提醒我」（`muted_session_ids`），任何范围下都不推。
//!    - 旧版 App 从没上报过（`None`）：只推「需要你输入」与 worker 冒泡——可操作、量少。
//!    - **Agent 对话等审批 / 等回答**：不看范围都推（agent 停在那里等人），只有单独关掉的不推；
//!      做完 / 退出仍按范围，`session_ids` 对 chatId、`resume_ids` 对 acpSessionId。
//! 3. **限流合并**：每台手机 `DEVICE_COOLDOWN` 内最多一条；冷却期内的事件攒着，冷却结束合成一条
//!    （同一会话只算一次；多个会话 →「N 个会话有更新」，点开进最急的那个）。
//!    - Agent 对话等审批 / 等回答例外：agent 一直卡着，只隔 `BLOCKED_CHAT_COOLDOWN` 就单独放行，其余继续攒；
//!    - 攒着的对话「等你处理」发之前再核对一次，已经处理掉的不发。
//!
//! 「用户正在电脑前 / 正在桌面上看这个会话」目前 web 进程拿不到信号（焦点窗格与键盘输入时间都在桌面端），
//! 这一层不做；手机正在看的会话由 App 前台横幅过滤（`willPresent`）。

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::watcher::{PushEvent, PushEventKind};

/// 每台手机两条推送之间的最短间隔。
pub const DEVICE_COOLDOWN: Duration = Duration::from_secs(120);
/// 等着用户的 Agent 对话只受这个短间隔限制（一口气来几个审批时仍合成一条）。
pub const BLOCKED_CHAT_COOLDOWN: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WatchScope {
    #[default]
    Watched,
    All,
}

/// 手机上报的关注列表（随登记持久化）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushWatch {
    #[serde(default)]
    pub scope: WatchScope,
    /// PTY 会话 id：最近在手机上打开 / 启动的，或手动打开了「提醒我」的。
    #[serde(default)]
    pub session_ids: Vec<String>,
    /// CLI 对话 id（收藏）：会话重启后 PTY id 会变，resume id 不变。
    #[serde(default)]
    pub resume_ids: Vec<String>,
    /// 手动关掉「提醒我」的 PTY 会话 id。
    #[serde(default)]
    pub muted_session_ids: Vec<String>,
}

/// 一批事件涉及的会话关系（编排父子 + resume id），由监视器按任务绑定 / 启动记录建好。
#[derive(Debug, Clone, Default)]
pub struct SessionGraph {
    /// worker 会话 → master 会话（master 的 PTY 已不在 / 是 Agent 对话时没有条目）。
    pub master_of: HashMap<String, String>,
    /// 全部编排 worker 会话（有父信息的派发任务）。
    pub workers: HashSet<String>,
    /// 派发过 worker 的会话。
    pub masters: HashSet<String>,
    /// PTY 会话 → CLI 对话 id。
    pub resume_of: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CandidateKind {
    /// 会话自己的事件。
    Own(PushEventKind),
    /// worker 冒泡到 master：`failed` = 出错 / 非零退出，否则 = 等输入。
    Workers { failed: bool, count: usize },
}

/// 候选来自 Agent 对话时附带的信息（文案与负载用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatRef {
    pub engine_id: String,
    pub acp_session_id: Option<String>,
    /// 引擎展示名（认不出工作空间时放在标题里）。
    pub engine_label: String,
    pub cwd: String,
    /// 对话标题。
    pub title: Option<String>,
}

/// 一条候选推送：`session_id` = 点开要去的会话（worker 冒泡时是 master；对话时是 chatId）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub session_id: String,
    pub kind: CandidateKind,
    /// `Some` = Agent 对话，`None` = 终端会话。
    pub chat: Option<ChatRef>,
}

impl Candidate {
    /// 会话自己在等用户处理（worker 冒泡不算：记在 master 名下）。
    pub fn waiting(&self) -> bool {
        matches!(&self.kind, CandidateKind::Own(kind) if kind.waiting())
    }

    fn blocked_chat(&self) -> bool {
        self.chat.is_some() && self.waiting()
    }

    /// 越小越急：等输入 > 出错 > 退出 > 做完。
    fn urgency(&self) -> u8 {
        match &self.kind {
            CandidateKind::Own(kind) if kind.waiting() => 0,
            CandidateKind::Workers { failed: false, .. } => 0,
            CandidateKind::Own(PushEventKind::Failed)
            | CandidateKind::Workers { failed: true, .. } => 1,
            CandidateKind::Own(PushEventKind::Exited(_)) => 2,
            CandidateKind::Own(_) => 3,
        }
    }
}

/// 事件 → 候选（worker 冒泡 / 丢弃）。
pub fn route(event: &PushEvent, graph: &SessionGraph) -> Option<Candidate> {
    if !graph.workers.contains(&event.session_id) {
        return Some(Candidate {
            session_id: event.session_id.clone(),
            kind: CandidateKind::Own(event.kind.clone()),
            chat: None,
        });
    }
    let failed = match event.kind {
        PushEventKind::NeedsInput | PushEventKind::NeedsApproval | PushEventKind::NeedsAnswer => {
            false
        }
        PushEventKind::Failed => true,
        PushEventKind::Exited(Some(code)) if code != 0 => true,
        // worker 做完 / 正常退出：master 自己会汇报
        PushEventKind::TurnFinished | PushEventKind::Exited(_) => return None,
    };
    // master 已不在（或是 Agent 对话）：落到 worker 自己身上，点开至少能看到是谁
    let target = graph
        .master_of
        .get(&event.session_id)
        .cloned()
        .unwrap_or_else(|| event.session_id.clone());
    Some(Candidate {
        session_id: target,
        kind: CandidateKind::Workers { failed, count: 1 },
        chat: None,
    })
}

/// 这台手机要不要这条。
pub fn wants(watch: Option<&PushWatch>, candidate: &Candidate, graph: &SessionGraph) -> bool {
    let waiting = candidate.waiting();
    let Some(watch) = watch else {
        // 旧版 App：只推需要处理的
        return waiting || matches!(candidate.kind, CandidateKind::Workers { .. });
    };
    if watch.muted_session_ids.contains(&candidate.session_id) {
        return false;
    }
    if waiting && candidate.chat.is_some() {
        return true;
    }
    let resume = match &candidate.chat {
        Some(chat) => chat.acp_session_id.as_ref(),
        None => graph.resume_of.get(&candidate.session_id),
    };
    match watch.scope {
        WatchScope::All => true,
        WatchScope::Watched => {
            matches!(candidate.kind, CandidateKind::Workers { .. })
                || graph.masters.contains(&candidate.session_id)
                || watch.session_ids.contains(&candidate.session_id)
                || resume.is_some_and(|resume| watch.resume_ids.contains(resume))
        }
    }
}

/// 冷却结束后发出去的一条。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outgoing {
    Single(Candidate),
    /// 多个会话合成一条：`lead` = 最急的那个（点开去它），`sessions` = 涉及的会话数。
    Summary {
        lead: Candidate,
        sessions: usize,
    },
}

#[derive(Debug, Default)]
struct DeviceQueue {
    last_sent: Option<Instant>,
    /// 最近一次可能带上等待中对话的推送（整体的一条也算）。
    last_blocked: Option<Instant>,
    pending: Vec<Candidate>,
}

/// 每台手机（按 APNs 令牌）的限流合并队列。
#[derive(Debug, Default)]
pub struct Coalescer {
    devices: HashMap<String, DeviceQueue>,
}

impl Coalescer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn offer(&mut self, device: &str, candidate: Candidate) {
        self.devices
            .entry(device.to_string())
            .or_default()
            .pending
            .push(candidate);
    }

    /// 冷却已过的手机各出一条（没有待发的不出）。`still_waiting` 核对攒着的对话「等你处理」还成不成立
    /// （只问对话：待处理数是准的；终端的「等输入」会和空闲来回抖，核对会把还在等的提醒丢掉）。
    pub fn drain(
        &mut self,
        now: Instant,
        still_waiting: impl Fn(&Candidate) -> bool,
    ) -> Vec<(String, Outgoing)> {
        let cooling = |at: Option<Instant>, cooldown: Duration| {
            at.is_some_and(|at| now.duration_since(at) < cooldown)
        };
        let mut out = Vec::new();
        for (device, queue) in &mut self.devices {
            queue
                .pending
                .retain(|candidate| !candidate.blocked_chat() || still_waiting(candidate));
            let pending = if !cooling(queue.last_sent, DEVICE_COOLDOWN) {
                std::mem::take(&mut queue.pending)
            } else if !cooling(queue.last_blocked, BLOCKED_CHAT_COOLDOWN) {
                let (blocked, rest) = std::mem::take(&mut queue.pending)
                    .into_iter()
                    .partition(Candidate::blocked_chat);
                queue.pending = rest;
                blocked
            } else {
                continue;
            };
            if pending.is_empty() {
                continue;
            }
            if !cooling(queue.last_sent, DEVICE_COOLDOWN) {
                queue.last_sent = Some(now);
            }
            queue.last_blocked = Some(now);
            out.push((device.clone(), merge(pending)));
        }
        out
    }

    /// 令牌作废 / 注销：忘掉它的队列。
    pub fn forget(&mut self, device: &str) {
        self.devices.remove(device);
    }
}

/// 同一会话合成一条（worker 冒泡累加个数、取最急的种类），再按会话数决定单条还是汇总。
fn merge(pending: Vec<Candidate>) -> Outgoing {
    let mut by_session: Vec<Candidate> = Vec::new();
    for candidate in pending {
        let Some(existing) = by_session
            .iter_mut()
            .find(|c| c.session_id == candidate.session_id)
        else {
            by_session.push(candidate);
            continue;
        };
        match (&mut existing.kind, &candidate.kind) {
            (
                CandidateKind::Workers { failed, count },
                CandidateKind::Workers {
                    failed: other_failed,
                    count: other,
                },
            ) => {
                *count += other;
                // 有一个在等输入就按「等你处理」报
                *failed = *failed && *other_failed;
            }
            _ => {
                if candidate.urgency() <= existing.urgency() {
                    *existing = candidate;
                }
            }
        }
    }
    let sessions = by_session.len();
    let lead = by_session
        .into_iter()
        .min_by_key(Candidate::urgency)
        .expect("pending is non-empty");
    if sessions == 1 {
        Outgoing::Single(lead)
    } else {
        Outgoing::Summary { lead, sessions }
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
