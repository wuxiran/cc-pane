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
//! 3. **限流合并**：每台手机 `DEVICE_COOLDOWN` 内最多一条；冷却期内的事件攒着，冷却结束合成一条
//!    （同一会话只算一次；多个会话 →「N 个会话有更新」，点开进最急的那个）。
//!
//! 「用户正在电脑前 / 正在桌面上看这个会话」目前 web 进程拿不到信号（焦点窗格与键盘输入时间都在桌面端），
//! 这一层不做；手机正在看的会话由 App 前台横幅过滤（`willPresent`）。

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::watcher::{PushEvent, PushEventKind};

/// 每台手机两条推送之间的最短间隔。
pub const DEVICE_COOLDOWN: Duration = Duration::from_secs(120);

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

/// 一条候选推送：`session_id` = 点开要去的会话（worker 冒泡时是 master）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub session_id: String,
    pub kind: CandidateKind,
}

impl Candidate {
    /// 越小越急：等输入 > 出错 > 退出 > 做完。
    fn urgency(&self) -> u8 {
        match &self.kind {
            CandidateKind::Own(PushEventKind::NeedsInput) => 0,
            CandidateKind::Workers { failed: false, .. } => 0,
            CandidateKind::Own(PushEventKind::Failed)
            | CandidateKind::Workers { failed: true, .. } => 1,
            CandidateKind::Own(PushEventKind::Exited(_)) => 2,
            CandidateKind::Own(PushEventKind::TurnFinished) => 3,
        }
    }
}

/// 事件 → 候选（worker 冒泡 / 丢弃）。
pub fn route(event: &PushEvent, graph: &SessionGraph) -> Option<Candidate> {
    if !graph.workers.contains(&event.session_id) {
        return Some(Candidate {
            session_id: event.session_id.clone(),
            kind: CandidateKind::Own(event.kind.clone()),
        });
    }
    let failed = match event.kind {
        PushEventKind::NeedsInput => false,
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
    })
}

/// 这台手机要不要这条。
pub fn wants(watch: Option<&PushWatch>, candidate: &Candidate, graph: &SessionGraph) -> bool {
    let Some(watch) = watch else {
        // 旧版 App：只推需要处理的
        return matches!(
            candidate.kind,
            CandidateKind::Own(PushEventKind::NeedsInput) | CandidateKind::Workers { .. }
        );
    };
    if watch.muted_session_ids.contains(&candidate.session_id) {
        return false;
    }
    match watch.scope {
        WatchScope::All => true,
        WatchScope::Watched => {
            matches!(candidate.kind, CandidateKind::Workers { .. })
                || graph.masters.contains(&candidate.session_id)
                || watch.session_ids.contains(&candidate.session_id)
                || graph
                    .resume_of
                    .get(&candidate.session_id)
                    .is_some_and(|resume| watch.resume_ids.contains(resume))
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

    /// 冷却已过的手机各出一条（没有待发的不出）。
    pub fn drain(&mut self, now: Instant) -> Vec<(String, Outgoing)> {
        let mut out = Vec::new();
        for (device, queue) in &mut self.devices {
            if queue.pending.is_empty() {
                continue;
            }
            if queue
                .last_sent
                .is_some_and(|at| now.duration_since(at) < DEVICE_COOLDOWN)
            {
                continue;
            }
            let pending = std::mem::take(&mut queue.pending);
            queue.last_sent = Some(now);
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
mod tests {
    use super::*;

    fn event(id: &str, kind: PushEventKind) -> PushEvent {
        PushEvent {
            session_id: id.into(),
            kind,
        }
    }

    fn graph() -> SessionGraph {
        let mut graph = SessionGraph::default();
        graph
            .workers
            .extend(["w1".to_string(), "w2".into(), "w3".into()]);
        graph.master_of.insert("w1".into(), "m".into());
        graph.master_of.insert("w2".into(), "m".into());
        graph.masters.insert("m".into());
        graph.resume_of.insert("fav".into(), "resume-fav".into());
        graph
    }

    fn own(id: &str, kind: PushEventKind) -> Candidate {
        Candidate {
            session_id: id.into(),
            kind: CandidateKind::Own(kind),
        }
    }

    #[test]
    fn workers_bubble_to_master_and_never_notify_themselves() {
        let graph = graph();
        let bubbled = route(&event("w1", PushEventKind::NeedsInput), &graph).unwrap();
        assert_eq!(bubbled.session_id, "m");
        assert_eq!(
            bubbled.kind,
            CandidateKind::Workers {
                failed: false,
                count: 1
            }
        );
        assert!(route(&event("w1", PushEventKind::TurnFinished), &graph).is_none());
        assert!(route(&event("w1", PushEventKind::Exited(Some(0))), &graph).is_none());
        let failed = route(&event("w2", PushEventKind::Exited(Some(2))), &graph).unwrap();
        assert_eq!(
            failed.kind,
            CandidateKind::Workers {
                failed: true,
                count: 1
            }
        );
        // master 不在：落到 worker 自己
        assert_eq!(
            route(&event("w3", PushEventKind::NeedsInput), &graph)
                .unwrap()
                .session_id,
            "w3"
        );
    }

    #[test]
    fn watched_scope_covers_opened_favorites_and_masters_only() {
        let graph = graph();
        let watch = PushWatch {
            session_ids: vec!["opened".into()],
            resume_ids: vec!["resume-fav".into()],
            ..PushWatch::default()
        };
        let finished = PushEventKind::TurnFinished;
        assert!(wants(
            Some(&watch),
            &own("opened", finished.clone()),
            &graph
        ));
        assert!(wants(Some(&watch), &own("fav", finished.clone()), &graph));
        assert!(wants(Some(&watch), &own("m", finished.clone()), &graph));
        assert!(!wants(
            Some(&watch),
            &own("random", finished.clone()),
            &graph
        ));
        assert!(!wants(
            Some(&watch),
            &own("random", PushEventKind::NeedsInput),
            &graph
        ));
        let bubble = route(&event("w1", PushEventKind::NeedsInput), &graph).unwrap();
        assert!(wants(Some(&watch), &bubble, &graph));
    }

    #[test]
    fn all_scope_and_mute_and_legacy() {
        let graph = graph();
        let all = PushWatch {
            scope: WatchScope::All,
            muted_session_ids: vec!["noisy".into()],
            ..PushWatch::default()
        };
        assert!(wants(
            Some(&all),
            &own("random", PushEventKind::TurnFinished),
            &graph
        ));
        assert!(!wants(
            Some(&all),
            &own("noisy", PushEventKind::NeedsInput),
            &graph
        ));
        // 旧版 App（没上报）：只推需要处理的
        assert!(wants(
            None,
            &own("random", PushEventKind::NeedsInput),
            &graph
        ));
        assert!(!wants(
            None,
            &own("random", PushEventKind::TurnFinished),
            &graph
        ));
        assert!(!wants(
            None,
            &own("random", PushEventKind::Exited(Some(1))),
            &graph
        ));
    }

    #[test]
    fn coalescer_caps_one_per_cooldown_and_summarises() {
        let mut coalescer = Coalescer::new();
        let t0 = Instant::now();
        coalescer.offer("phone", own("a", PushEventKind::TurnFinished));
        let first = coalescer.drain(t0);
        assert_eq!(
            first,
            vec![(
                "phone".to_string(),
                Outgoing::Single(own("a", PushEventKind::TurnFinished))
            )]
        );
        // 冷却期内：攒着
        coalescer.offer("phone", own("b", PushEventKind::TurnFinished));
        coalescer.offer("phone", own("c", PushEventKind::NeedsInput));
        coalescer.offer("phone", own("b", PushEventKind::TurnFinished));
        assert!(coalescer.drain(t0 + Duration::from_secs(30)).is_empty());
        let later = coalescer.drain(t0 + DEVICE_COOLDOWN);
        assert_eq!(
            later,
            vec![(
                "phone".to_string(),
                Outgoing::Summary {
                    lead: own("c", PushEventKind::NeedsInput),
                    sessions: 2
                }
            )]
        );
        // 发完清空
        assert!(coalescer.drain(t0 + DEVICE_COOLDOWN * 3).is_empty());
    }

    #[test]
    fn coalescer_merges_worker_bubbles_per_master() {
        let mut coalescer = Coalescer::new();
        let graph = graph();
        coalescer.offer(
            "phone",
            route(&event("w1", PushEventKind::NeedsInput), &graph).unwrap(),
        );
        coalescer.offer(
            "phone",
            route(&event("w2", PushEventKind::Failed), &graph).unwrap(),
        );
        let out = coalescer.drain(Instant::now());
        assert_eq!(
            out[0].1,
            Outgoing::Single(Candidate {
                session_id: "m".into(),
                kind: CandidateKind::Workers {
                    failed: false,
                    count: 2
                }
            })
        );
    }

    #[test]
    fn devices_are_limited_independently() {
        let mut coalescer = Coalescer::new();
        let t0 = Instant::now();
        coalescer.offer("a", own("s", PushEventKind::NeedsInput));
        coalescer.drain(t0);
        coalescer.offer("a", own("s", PushEventKind::NeedsInput));
        coalescer.offer("b", own("s", PushEventKind::NeedsInput));
        let out = coalescer.drain(t0 + Duration::from_secs(1));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, "b");
    }

    #[test]
    fn watch_deserializes_with_defaults() {
        let watch: PushWatch = serde_json::from_str(r#"{"sessionIds":["x"]}"#).unwrap();
        assert_eq!(watch.scope, WatchScope::Watched);
        assert_eq!(watch.session_ids, vec!["x".to_string()]);
        let all: PushWatch = serde_json::from_str(r#"{"scope":"all"}"#).unwrap();
        assert_eq!(all.scope, WatchScope::All);
    }
}
