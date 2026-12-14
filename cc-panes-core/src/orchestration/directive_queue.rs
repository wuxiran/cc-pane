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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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

#[derive(Debug, Clone)]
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
mod tests {
    use super::super::test_support::*;
    use super::*;

    #[test]
    fn pending_directive_queue_enforces_message_identity_fifo_ttl_and_limit() {
        let now = std::time::Instant::now();
        let mut map = PendingDirectiveMap::new();
        let first = test_pending_directive("leader", "worker", "session", "first", now);
        let second = test_pending_directive("leader", "worker", "session", "second", now);
        enqueue_pending_directive(&mut map, "session", first.clone(), now);
        enqueue_pending_directive(&mut map, "session", second.clone(), now);
        let mut duplicate = first.clone();
        duplicate.queued_at = now + std::time::Duration::from_secs(1);
        duplicate.attempt = 2;
        duplicate.message = "must not replace the original".to_owned();
        let deduped = enqueue_pending_directive(&mut map, "session", duplicate, now);
        assert_eq!(deduped.queue_len, 2);
        assert!(deduped.discarded.is_empty());
        assert_eq!(map["session"][0].id, first.id);
        assert_eq!(map["session"][0].queued_at, now);
        assert_eq!(map["session"][0].message, first.message);
        assert_eq!(map["session"][0].attempt, 2);
        assert_eq!(map["session"][1].id, second.id);

        let later = now + std::time::Duration::from_secs(PENDING_DIRECTIVE_TTL_SECS + 1);
        let batch = take_pending_directives(&mut map, "session", later);
        assert!(batch.directives.is_empty());
        assert_eq!(batch.discarded.len(), 2);
        assert!(batch
            .discarded
            .iter()
            .all(|discarded| discarded.reason == "expired"));

        for index in 0..=PENDING_DIRECTIVE_MAX_PER_SESSION {
            let directive = test_pending_directive(
                "leader",
                "worker",
                "session",
                &format!("item-{index}"),
                now,
            );
            enqueue_pending_directive(&mut map, "session", directive, now);
        }
        assert_eq!(map["session"].len(), PENDING_DIRECTIVE_MAX_PER_SESSION);
        assert!(map["session"]
            .iter()
            .all(|directive| directive.message != "message-item-0"));
    }

    #[test]
    fn directive_target_resolution_authorizes_leader_and_plan_broadcast() {
        let service = directive_test_service();
        let (leader, workers) = register_directive_plan(&service, &["worker-idle", "worker-busy"]);

        let (_, plan_targets) =
            resolve_directive_targets(&service, "leader-session", None, Some(&leader.id))
                .expect("leader plan broadcast");
        assert_eq!(plan_targets.len(), 2);

        let (_, single_target) =
            resolve_directive_targets(&service, "leader-session", Some("worker-idle"), None)
                .expect("leader single worker");
        assert_eq!(single_target.len(), 1);
        assert_eq!(single_target[0].worker_binding_id, workers[0].id);

        let denied = resolve_directive_targets(&service, "worker-idle", Some("worker-busy"), None)
            .expect_err("worker cannot impersonate leader");
        assert!(denied.contains("不是已登记的 plan leader"));
    }

    #[test]
    fn pending_directive_ttl_is_strictly_greater_than_ttl_secs() {
        let now = std::time::Instant::now();
        let mut map = PendingDirectiveMap::new();
        enqueue_pending_directive(
            &mut map,
            "session",
            test_pending_directive("leader", "worker", "session", "a", now),
            now,
        );
        let at_ttl = now + std::time::Duration::from_secs(PENDING_DIRECTIVE_TTL_SECS);
        assert!(prune_expired_pending_directives(&mut map, "session", at_ttl).is_empty());
        let batch = take_pending_directives(&mut map, "session", at_ttl);
        assert_eq!(batch.directives.len(), 1);
        assert!(batch.discarded.is_empty());
    }

    #[test]
    fn prune_expired_directives_keeps_live_entries_and_removes_emptied_key() {
        let now = std::time::Instant::now();
        let later = now + std::time::Duration::from_secs(10);
        let past_ttl = now + std::time::Duration::from_secs(PENDING_DIRECTIVE_TTL_SECS + 1);
        let mut map = PendingDirectiveMap::new();
        let old = test_pending_directive("leader", "worker", "session", "old", now);
        let fresh = test_pending_directive("leader", "worker", "session", "fresh", later);
        enqueue_pending_directive(&mut map, "session", old.clone(), now);
        enqueue_pending_directive(&mut map, "session", fresh.clone(), now);

        let discarded = prune_expired_pending_directives(&mut map, "session", past_ttl);
        assert_eq!(discarded.len(), 1);
        assert_eq!(discarded[0].directive.id, old.id);
        assert_eq!(discarded[0].reason, "expired");
        assert_eq!(map["session"].len(), 1);
        assert_eq!(map["session"][0].id, fresh.id);

        let much_later = later + std::time::Duration::from_secs(PENDING_DIRECTIVE_TTL_SECS + 1);
        let discarded = prune_expired_pending_directives(&mut map, "session", much_later);
        assert_eq!(discarded.len(), 1);
        assert!(!map.contains_key("session"));

        // 没有这个 key：不插入空队列。
        assert!(prune_expired_pending_directives(&mut map, "missing", much_later).is_empty());
        assert!(!map.contains_key("missing"));
    }

    #[test]
    fn enqueue_discards_expired_entries_before_matching_a_repeated_id() {
        let now = std::time::Instant::now();
        let past_ttl = now + std::time::Duration::from_secs(PENDING_DIRECTIVE_TTL_SECS + 1);
        let mut map = PendingDirectiveMap::new();
        let original = test_pending_directive("leader", "worker", "session", "a", now);
        enqueue_pending_directive(&mut map, "session", original.clone(), now);

        let mut repeat = original.clone();
        repeat.queued_at = past_ttl;
        repeat.message = "re-sent body".to_string();
        let result = enqueue_pending_directive(&mut map, "session", repeat, past_ttl);
        assert_eq!(result.queue_len, 1);
        assert_eq!(result.discarded.len(), 1);
        assert_eq!(result.discarded[0].reason, "expired");
        assert_eq!(result.discarded[0].directive.message, original.message);
        assert_eq!(map["session"][0].message, "re-sent body");
        assert_eq!(map["session"][0].queued_at, past_ttl);
    }

    #[test]
    fn directive_overflow_discards_the_oldest_of_the_same_kind() {
        let now = std::time::Instant::now();
        let mut map = PendingDirectiveMap::new();
        let mut ids = Vec::new();
        for index in 0..PENDING_DIRECTIVE_MAX_PER_SESSION {
            let directive =
                test_pending_directive("leader", "worker", "session", &format!("{index}"), now);
            ids.push(directive.id.clone());
            let result = enqueue_pending_directive(&mut map, "session", directive, now);
            assert!(result.discarded.is_empty());
            assert_eq!(result.queue_len, index + 1);
        }
        let overflow = test_pending_directive("leader", "worker", "session", "overflow", now);
        let result = enqueue_pending_directive(&mut map, "session", overflow.clone(), now);
        assert_eq!(result.queue_len, PENDING_DIRECTIVE_MAX_PER_SESSION);
        assert_eq!(result.discarded.len(), 1);
        assert_eq!(result.discarded[0].reason, "queue-overflow");
        assert_eq!(result.discarded[0].directive.id, ids[0]);
        assert_eq!(map["session"][0].id, ids[1]);
        assert_eq!(map["session"].last().unwrap().id, overflow.id);
    }

    #[test]
    fn take_and_clear_directives_return_fifo_order_and_remove_the_key() {
        let now = std::time::Instant::now();
        let mut map = PendingDirectiveMap::new();
        let first = test_pending_directive("leader", "worker", "session", "1", now);
        let second = test_pending_directive("leader", "worker", "session", "2", now);
        enqueue_pending_directive(&mut map, "session", first.clone(), now);
        enqueue_pending_directive(&mut map, "session", second.clone(), now);
        enqueue_pending_directive(
            &mut map,
            "other",
            test_pending_directive("leader", "worker", "other", "3", now),
            now,
        );

        let batch = take_pending_directives(&mut map, "session", now);
        let order: Vec<_> = batch.directives.iter().map(|d| d.id.clone()).collect();
        assert_eq!(order, vec![first.id, second.id]);
        assert!(!map.contains_key("session"));
        assert!(take_pending_directives(&mut map, "session", now)
            .directives
            .is_empty());

        assert_eq!(clear_pending_directives(&mut map, "other").len(), 1);
        assert!(map.is_empty());
        assert!(clear_pending_directives(&mut map, "other").is_empty());
    }

    #[test]
    fn directive_target_resolution_error_branches_keep_their_messages() {
        let service = directive_test_service();
        let (leader, workers) = register_directive_plan(&service, &["worker-a"]);
        let (other_leader, other_workers) = {
            use crate::models::task_binding::{
                RegisterPlanLeaderRequest, RegisterPlanWorkerRequest,
            };
            let other = service
                .register_plan_leader(RegisterPlanLeaderRequest {
                    plan_path: "D:/repo/.claude/plans/other.md".to_string(),
                    project_path: "D:/repo".to_string(),
                    title: None,
                    prompt: None,
                    session_id: Some("other-leader-session".to_string()),
                    resume_id: None,
                    pane_id: None,
                    tab_id: None,
                    workspace_name: None,
                    cli_tool: None,
                    metadata: None,
                })
                .expect("register other leader");
            let worker = service
                .register_plan_worker(RegisterPlanWorkerRequest {
                    leader_id: Some(other.id.clone()),
                    plan_path: None,
                    session_id: "other-worker".to_string(),
                    project_path: "D:/repo".to_string(),
                    title: None,
                    prompt: None,
                    resume_id: None,
                    pane_id: None,
                    tab_id: None,
                    workspace_name: None,
                    cli_tool: None,
                    worker_kind: None,
                    metadata: None,
                })
                .expect("register other worker");
            (other, vec![worker])
        };
        let err = |caller: &str, worker: Option<&str>, plan: Option<&str>| {
            resolve_directive_targets(&service, caller, worker, plan)
                .expect_err("expected an error")
        };

        assert_eq!(
            err("nobody", Some("worker-a"), None),
            "拒绝 send_to_worker：调用方未登记 TaskBinding"
        );
        assert_eq!(
            err("leader-session", Some("   "), None),
            "workerSessionId 不能为空"
        );
        assert_eq!(
            err("leader-session", Some("ghost"), None),
            "workerSessionId 'ghost' 未登记"
        );
        assert_eq!(
            err("leader-session", Some("other-worker"), None),
            "拒绝 send_to_worker：目标不是该 leader 的已登记 worker"
        );
        // 目标是另一个 leader（角色不是 worker）。
        assert_eq!(
            err("leader-session", Some("other-leader-session"), None),
            "拒绝 send_to_worker：目标不是该 leader 的已登记 worker"
        );
        assert_eq!(err("leader-session", None, Some("  ")), "planId 不能为空");
        assert_eq!(
            err("leader-session", None, Some(&other_leader.id)),
            "拒绝 send_to_worker：planId 不属于调用方 leader"
        );
        assert_eq!(
            err("leader-session", Some("worker-a"), Some(&leader.id)),
            "workerSessionId 与 planId 只能提供一个"
        );
        assert_eq!(
            err("leader-session", None, None),
            "必须提供 workerSessionId 或 planId"
        );

        let (_, lonely) = register_directive_plan_without_workers(&service);
        assert_eq!(
            err("lonely-leader-session", None, Some(&lonely)),
            "planId 尚未登记 worker"
        );

        // 成功路径：两侧空白被去掉，目标字段来自 worker 绑定。
        let (resolved_leader, targets) =
            resolve_directive_targets(&service, "leader-session", Some("  worker-a  "), None)
                .expect("trimmed worker session resolves");
        assert_eq!(resolved_leader.id, leader.id);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].worker_binding_id, workers[0].id);
        assert_eq!(targets[0].session_id.as_deref(), Some("worker-a"));
        assert_eq!(targets[0].project_path, "D:/repo");
        let (_, plan_targets) = resolve_directive_targets(
            &service,
            "leader-session",
            None,
            Some(&format!(" {} ", leader.id)),
        )
        .expect("trimmed plan id resolves");
        assert_eq!(plan_targets.len(), 1);
        assert_eq!(other_workers.len(), 1);
    }

    fn register_directive_plan_without_workers(
        service: &crate::services::TaskBindingService,
    ) -> (TaskBinding, String) {
        let leader = service
            .register_plan_leader(crate::models::task_binding::RegisterPlanLeaderRequest {
                plan_path: "D:/repo/.claude/plans/lonely.md".to_string(),
                project_path: "D:/repo".to_string(),
                title: None,
                prompt: None,
                session_id: Some("lonely-leader-session".to_string()),
                resume_id: None,
                pane_id: None,
                tab_id: None,
                workspace_name: None,
                cli_tool: None,
                metadata: None,
            })
            .expect("register lonely leader");
        let id = leader.id.clone();
        (leader, id)
    }

    /// 补投 directive 的寿命与上限按字面值锁住（不经常量）：30 分钟（含整 30 分钟那一刻），
    /// 每个目标会话每个类别 32 条（leader 指令与 tab 消息互不挤占）。
    #[test]
    fn pending_directive_lifetime_and_per_kind_cap_match_the_contract() {
        let now = std::time::Instant::now();
        let mut map = PendingDirectiveMap::new();
        let directive = test_pending_directive("leader", "worker", "session", "ttl", now);
        enqueue_pending_directive(&mut map, "session", directive.clone(), now);
        let kept = take_pending_directives(
            &mut map,
            "session",
            now + std::time::Duration::from_secs(1_800),
        );
        assert_eq!(kept.directives.len(), 1);
        enqueue_pending_directive(&mut map, "session", directive, now);
        let gone = take_pending_directives(
            &mut map,
            "session",
            now + std::time::Duration::from_secs(1_801),
        );
        assert!(gone.directives.is_empty());
        assert_eq!(gone.discarded[0].reason, "expired");

        for index in 0..32 {
            let leader =
                test_pending_directive("leader", "worker", "session", &format!("l{index}"), now);
            let mut tab = test_pending_directive("", "", "session", &format!("t{index}"), now);
            tab.kind = DirectiveKind::TabMessage;
            assert!(enqueue_pending_directive(&mut map, "session", leader, now)
                .discarded
                .is_empty());
            assert!(enqueue_pending_directive(&mut map, "session", tab, now)
                .discarded
                .is_empty());
        }
        assert_eq!(map["session"].len(), 64);
        let overflow = test_pending_directive("leader", "worker", "session", "l32", now);
        let result = enqueue_pending_directive(&mut map, "session", overflow, now);
        assert_eq!(result.queue_len, 64);
        assert_eq!(result.discarded.len(), 1);
        assert_eq!(result.discarded[0].reason, "queue-overflow");
        assert_eq!(result.discarded[0].directive.message, "message-l0");
    }
}
