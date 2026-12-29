//! leader directive / 跨面板消息补投队列的纯逻辑：队列数据结构、入队（id 去重 /
//! TTL / 按类别上限）、取出、清空、过期清理，以及 send_to_worker 的目标解析。
//! 投递本身（读会话状态、写 PTY、发管道事件、记 metadata）留在桌面端。
use std::collections::HashMap;

use crate::models::task_binding::{TaskBinding, TaskBindingRole};

// ============ leader directive 补投队列 ============

pub const PENDING_DIRECTIVE_TTL_SECS: u64 = 30 * 60;
pub const PENDING_DIRECTIVE_MAX_PER_SESSION: usize = 32;
#[derive(Debug, Clone)]
pub struct DirectiveTarget {
    pub worker_binding_id: String,
    pub session_id: Option<String>,
    pub project_path: String,
}

/// 补投队列里一条消息的来源类别。两类共用同一条「忙时排队、空闲补投」引擎，
/// 只在投递文本前缀与 leader 元数据记账上有区别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DirectiveKind {
    /// send_to_worker：leader → 已登记 worker，文本带 `[leader-directive]` 前缀，
    /// 事件记进 leader TaskBinding 的 `directiveEvents`。
    LeaderDirective,
    /// message_tab：按 tabId 寻址的跨面板消息。来源头已由调用方拼进 `message`，
    /// 无 TaskBinding 可记账（两个 binding id 均为空串），寻址信息在 `tab_route`。
    TabMessage,
}

/// TabMessage 的寻址与回执信息：目标会话终止/不存在时按 `tab_id` 重新解析转投，
/// 仍投不了就给发送方 tab 回投一条「未送达」说明（见 `tab_message_recovery`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TabMessageRoute {
    /// 目标标签（跨重启稳定）
    pub tab_id: String,
    /// 发送方标签；未知时未送达只能打 warn 日志
    pub sender_tab_id: Option<String>,
    /// 发送时发送方所在会话：provenance 解析不到发送方 tab 时的兜底回执地址
    pub sender_session_id: Option<String>,
    /// 已转投次数（有上限，防来回弹）
    pub reroutes: u8,
    /// 本条就是「未送达」回执：自身再失败只记日志，不再回执
    pub notice: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PendingDirective {
    pub id: String,
    pub kind: DirectiveKind,
    pub leader_binding_id: String,
    pub worker_binding_id: String,
    pub worker_session_id: String,
    pub workspace_id: String,
    pub message: String,
    pub submit: bool,
    pub attempt: u32,
    #[serde(with = "super::queue_time")]
    pub queued_at: std::time::Instant,
    /// 仅 TabMessage 有值
    pub tab_route: Option<TabMessageRoute>,
}

/// 通用目标 session 队列；角色和授权规则不进入存储层。
pub type PendingDirectiveMap = HashMap<String, Vec<PendingDirective>>;

#[derive(Debug)]
pub struct DiscardedDirective {
    pub directive: PendingDirective,
    pub reason: &'static str,
}

pub struct DirectiveEnqueueResult {
    pub queue_len: usize,
    pub discarded: Vec<DiscardedDirective>,
}

pub struct PendingDirectiveBatch {
    pub directives: Vec<PendingDirective>,
    pub discarded: Vec<DiscardedDirective>,
}

fn pending_directive_expired(directive: &PendingDirective, now: std::time::Instant) -> bool {
    now.saturating_duration_since(directive.queued_at).as_secs() > PENDING_DIRECTIVE_TTL_SECS
}

/// Independent message IDs are FIFO. A repeated internal delivery ID retains its
/// original position, content and TTL; another call, even with equal text, is a new message.
/// TTL pruning and the bounded oldest-first overflow policy remain unchanged.
pub fn enqueue_pending_directive(
    map: &mut PendingDirectiveMap,
    target_session_id: &str,
    directive: PendingDirective,
    now: std::time::Instant,
) -> DirectiveEnqueueResult {
    let queue = map.entry(target_session_id.to_string()).or_default();
    let mut discarded = Vec::new();
    queue.retain(|queued| {
        let reason = if pending_directive_expired(queued, now) {
            Some("expired")
        } else {
            None
        };
        if let Some(reason) = reason {
            discarded.push(DiscardedDirective {
                directive: queued.clone(),
                reason,
            });
            false
        } else {
            true
        }
    });
    if let Some(existing) = queue.iter_mut().find(|queued| queued.id == directive.id) {
        existing.attempt = existing.attempt.max(directive.attempt);
        return DirectiveEnqueueResult {
            queue_len: queue.len(),
            discarded,
        };
    }
    // 上限按类别分开计数：tab 消息再多也挤不掉 leader 指令，反之亦然。
    let kind = directive.kind;
    queue.push(directive);
    if queue.iter().filter(|queued| queued.kind == kind).count() > PENDING_DIRECTIVE_MAX_PER_SESSION
    {
        if let Some(oldest) = queue.iter().position(|queued| queued.kind == kind) {
            discarded.push(DiscardedDirective {
                directive: queue.remove(oldest),
                reason: "queue-overflow",
            });
        }
    }
    DirectiveEnqueueResult {
        queue_len: queue.len(),
        discarded,
    }
}

pub fn take_pending_directives(
    map: &mut PendingDirectiveMap,
    target_session_id: &str,
    now: std::time::Instant,
) -> PendingDirectiveBatch {
    let mut directives = Vec::new();
    let mut discarded = Vec::new();
    for directive in map.remove(target_session_id).unwrap_or_default() {
        if pending_directive_expired(&directive, now) {
            discarded.push(DiscardedDirective {
                directive,
                reason: "expired",
            });
        } else {
            directives.push(directive);
        }
    }
    PendingDirectiveBatch {
        directives,
        discarded,
    }
}

pub fn clear_pending_directives(
    map: &mut PendingDirectiveMap,
    target_session_id: &str,
) -> Vec<PendingDirective> {
    map.remove(target_session_id).unwrap_or_default()
}

pub fn prune_expired_pending_directives(
    map: &mut PendingDirectiveMap,
    target_session_id: &str,
    now: std::time::Instant,
) -> Vec<DiscardedDirective> {
    let mut discarded = Vec::new();
    let remove_key = {
        let Some(queue) = map.get_mut(target_session_id) else {
            return discarded;
        };
        queue.retain(|directive| {
            if pending_directive_expired(directive, now) {
                discarded.push(DiscardedDirective {
                    directive: directive.clone(),
                    reason: "expired",
                });
                false
            } else {
                true
            }
        });
        queue.is_empty()
    };
    if remove_key {
        map.remove(target_session_id);
    }
    discarded
}

pub fn resolve_directive_targets(
    service: &crate::services::TaskBindingService,
    caller_session_id: &str,
    worker_session_id: Option<&str>,
    plan_id: Option<&str>,
) -> std::result::Result<(TaskBinding, Vec<DirectiveTarget>), String> {
    let leader = service
        .find_by_session_id(caller_session_id)
        .map_err(|error| format!("查询调用方 TaskBinding 失败: {}", error))?
        .ok_or_else(|| "拒绝 send_to_worker：调用方未登记 TaskBinding".to_string())?;
    if leader.role != TaskBindingRole::Leader {
        return Err("拒绝 send_to_worker：调用方不是已登记的 plan leader".to_string());
    }

    match (worker_session_id, plan_id) {
        (Some(worker_session_id), None) => {
            let worker_session_id = worker_session_id.trim();
            if worker_session_id.is_empty() {
                return Err("workerSessionId 不能为空".to_string());
            }
            let worker = service
                .find_by_session_id(worker_session_id)
                .map_err(|error| format!("查询 worker TaskBinding 失败: {}", error))?
                .ok_or_else(|| format!("workerSessionId '{}' 未登记", worker_session_id))?;
            if worker.role != TaskBindingRole::Worker
                || worker.parent_id.as_deref() != Some(leader.id.as_str())
            {
                return Err("拒绝 send_to_worker：目标不是该 leader 的已登记 worker".to_string());
            }
            Ok((
                leader,
                vec![DirectiveTarget {
                    worker_binding_id: worker.id,
                    session_id: worker.session_id,
                    project_path: worker.project_path,
                }],
            ))
        }
        (None, Some(plan_id)) => {
            let plan_id = plan_id.trim();
            if plan_id.is_empty() {
                return Err("planId 不能为空".to_string());
            }
            if plan_id != leader.id {
                return Err("拒绝 send_to_worker：planId 不属于调用方 leader".to_string());
            }
            let collaboration = service
                .get_plan_collaboration(
                    crate::models::task_binding::PlanCollaborationKey {
                        leader_id: Some(plan_id.to_string()),
                        plan_path: None,
                        normalized_plan_path: None,
                    },
                    true,
                )
                .map_err(|error| format!("查询 plan workers 失败: {}", error))?;
            if collaboration.workers.is_empty() {
                return Err("planId 尚未登记 worker".to_string());
            }
            let targets = collaboration
                .workers
                .into_iter()
                .map(|worker| DirectiveTarget {
                    worker_binding_id: worker.id,
                    session_id: worker.session_id,
                    project_path: worker.project_path,
                })
                .collect();
            Ok((leader, targets))
        }
        (Some(_), Some(_)) => Err("workerSessionId 与 planId 只能提供一个".to_string()),
        (None, None) => Err("必须提供 workerSessionId 或 planId".to_string()),
    }
}

#[cfg(test)]
#[path = "directive_queue_tests.rs"]
mod tests;
