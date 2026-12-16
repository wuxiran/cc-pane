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
        let directive =
            test_pending_directive("leader", "worker", "session", &format!("item-{index}"), now);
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
        use crate::models::task_binding::{RegisterPlanLeaderRequest, RegisterPlanWorkerRequest};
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
        resolve_directive_targets(&service, caller, worker, plan).expect_err("expected an error")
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
