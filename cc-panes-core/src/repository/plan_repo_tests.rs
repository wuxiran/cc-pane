use super::*;
use crate::models::plan::PlanTag;
use std::path::PathBuf;

fn make_db() -> Arc<Database> {
    // 内存 DB；Database::new_fallback 会跑全部 migrations
    Arc::new(Database::new_fallback().expect("fallback db"))
}

fn sample_req(archived_path: &str, project: &str) -> UpsertPlanRequest {
    UpsertPlanRequest {
        task_binding_id: None,
        workspace_name: Some("cc-pane".to_string()),
        project_path: project.to_string(),
        session_id: Some("sess-1".to_string()),
        plan_path: "/tmp/plan.md".to_string(),
        archived_path: archived_path.to_string(),
        tag: PlanTag {
            intent: Some("test intent".to_string()),
            tags: vec!["a".into(), "b".into()],
            scope: vec!["x".into()],
            risk: Some("low".into()),
            followups: Some("fu".into()),
        },
    }
}

#[test]
fn upsert_dedup_by_archived_path() {
    let db = make_db();
    let repo = PlanRepository::new(db.clone());
    let req = sample_req("/tmp/archived/p1.md", "/proj/a");

    let id1 = repo.upsert(&req, 1000).unwrap();
    let id2 = repo.upsert(&req, 2000).unwrap();
    assert_eq!(id1, id2, "same archived_path should not create new row");

    let p = repo.get(id1).unwrap().unwrap();
    assert_eq!(p.intent.as_deref(), Some("test intent"));
    assert_eq!(p.recall_count, 0);
    assert!(!p.archived);
}

#[test]
fn list_recent_prefers_workspace() {
    let db = make_db();
    let repo = PlanRepository::new(db.clone());

    let mut r1 = sample_req("/tmp/p1.md", "/proj/a");
    r1.workspace_name = Some("ws".into());
    repo.upsert(&r1, 100).unwrap();

    let mut r2 = sample_req("/tmp/p2.md", "/proj/b");
    r2.workspace_name = Some("ws".into());
    repo.upsert(&r2, 200).unwrap();

    // 同 workspace 两条都应返回
    let items = repo
        .list_recent_by_scope(Some("ws"), "/proj/a", 10)
        .unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].archived_path, "/tmp/p2.md"); // 按 created_at DESC
}

#[test]
fn list_recent_falls_back_to_project_when_no_workspace() {
    let db = make_db();
    let repo = PlanRepository::new(db.clone());

    let mut r1 = sample_req("/tmp/p1.md", "/proj/a");
    r1.workspace_name = None;
    repo.upsert(&r1, 100).unwrap();
    let mut r2 = sample_req("/tmp/p2.md", "/proj/b");
    r2.workspace_name = None;
    repo.upsert(&r2, 200).unwrap();

    let items = repo.list_recent_by_scope(None, "/proj/a", 10).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].project_path, "/proj/a");
}

#[test]
fn search_matches_intent_and_orders_by_recall_count() {
    let db = make_db();
    let repo = PlanRepository::new(db.clone());

    let mut r1 = sample_req("/tmp/p1.md", "/proj/a");
    r1.tag.intent = Some("hook plan db".into());
    let id1 = repo.upsert(&r1, 100).unwrap();

    let mut r2 = sample_req("/tmp/p2.md", "/proj/a");
    r2.tag.intent = Some("hook plan db".into());
    let id2 = repo.upsert(&r2, 200).unwrap();

    // p1 被多次召回（不同 session 各一次）
    repo.bump_recall("s1", &[id1], 1000).unwrap();
    repo.bump_recall("s2", &[id1], 2000).unwrap();
    repo.bump_recall("s3", &[id2], 3000).unwrap();

    let items = repo.search(Some("cc-pane"), "/proj/a", "hook", 10).unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].id, id1, "p1 has higher recall_count");
    assert_eq!(items[0].recall_count, 2);
    assert_eq!(items[1].recall_count, 1);
}

#[test]
fn bump_recall_session_dedup() {
    let db = make_db();
    let repo = PlanRepository::new(db.clone());
    let req = sample_req("/tmp/p1.md", "/proj/a");
    let id = repo.upsert(&req, 100).unwrap();

    // 同 session 重复调用，只 +1 一次
    let n1 = repo.bump_recall("sess-X", &[id], 1000).unwrap();
    let n2 = repo.bump_recall("sess-X", &[id], 2000).unwrap();
    assert_eq!(n1, 1);
    assert_eq!(n2, 0);

    let p = repo.get(id).unwrap().unwrap();
    assert_eq!(p.recall_count, 1);
    assert_eq!(p.last_recalled_at, Some(1000));

    // 换个 session，应再 +1
    let n3 = repo.bump_recall("sess-Y", &[id], 3000).unwrap();
    assert_eq!(n3, 1);
    let p = repo.get(id).unwrap().unwrap();
    assert_eq!(p.recall_count, 2);
    assert_eq!(p.last_recalled_at, Some(3000));
}

/// 关键回归：同毫秒同 session 同 plan 重复调用 bump_recall，必须只 +1 一次。
/// 旧实现用 `WHERE first_recalled_at == now_ms` 反查 dedup 表，会撕开去重。
/// 新实现走事务 + INSERT RETURNING，第二次 RETURNING 为空，update 不会再加。
#[test]
fn bump_recall_same_millisecond_dedup() {
    let db = make_db();
    let repo = PlanRepository::new(db.clone());
    let req = sample_req("/tmp/p1.md", "/proj/a");
    let id = repo.upsert(&req, 100).unwrap();

    let now = 5_000_000i64;
    let n1 = repo.bump_recall("sess-X", &[id], now).unwrap();
    let n2 = repo.bump_recall("sess-X", &[id], now).unwrap(); // 同毫秒
    let n3 = repo.bump_recall("sess-X", &[id], now).unwrap(); // 再来一次
    assert_eq!(n1, 1);
    assert_eq!(n2, 0);
    assert_eq!(n3, 0);

    let p = repo.get(id).unwrap().unwrap();
    assert_eq!(p.recall_count, 1, "must NOT double-count on same ms");
    assert_eq!(p.last_recalled_at, Some(now));
}

#[test]
fn archived_plans_excluded_from_list_and_search() {
    let db = make_db();
    let repo = PlanRepository::new(db.clone());
    let req = sample_req("/tmp/p1.md", "/proj/a");
    let id = repo.upsert(&req, 100).unwrap();

    repo.set_archived(id, true).unwrap();
    assert_eq!(
        repo.list_recent_by_scope(Some("cc-pane"), "/proj/a", 10)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        repo.search(Some("cc-pane"), "/proj/a", "test", 10)
            .unwrap()
            .len(),
        0
    );

    // 恢复后又可见
    repo.set_archived(id, false).unwrap();
    assert_eq!(
        repo.list_recent_by_scope(Some("cc-pane"), "/proj/a", 10)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn empty_tags_and_scope_yield_null_json() {
    let db = make_db();
    let repo = PlanRepository::new(db.clone());
    let mut req = sample_req("/tmp/p1.md", "/proj/a");
    req.tag.tags = vec![];
    req.tag.scope = vec![];
    let id = repo.upsert(&req, 100).unwrap();
    let p = repo.get(id).unwrap().unwrap();
    assert!(p.tags_json.is_none());
    assert!(p.scope_json.is_none());
}

/// 关键回归：keyword 含 LIKE 通配符（% / _）时应被转义为字面字符，
/// 不能匹配 scope 内所有 plan、不能造成 recall_count 污染。
#[test]
fn search_escapes_like_wildcards() {
    let db = make_db();
    let repo = PlanRepository::new(db.clone());

    let mut a = sample_req("/tmp/a.md", "/proj/p");
    a.tag.intent = Some("hook plan db".into());
    repo.upsert(&a, 100).unwrap();
    let mut b = sample_req("/tmp/b.md", "/proj/p");
    b.tag.intent = Some("contains 50% discount".into()); // 真有 % 字面
    repo.upsert(&b, 200).unwrap();

    // 关键词 "%" 字面应只匹配 b（"50% discount" 含 % 字面），不该匹配 a
    let items = repo.search(Some("cc-pane"), "/proj/p", "%", 10).unwrap();
    assert_eq!(items.len(), 1);
    assert!(items[0]
        .intent
        .as_deref()
        .unwrap_or_default()
        .contains("50%"));

    // 关键词 "_" 字面应不匹配任何（两条 intent 里都没下划线）
    let items = repo.search(Some("cc-pane"), "/proj/p", "_", 10).unwrap();
    assert_eq!(items.len(), 0);
}

/// 关键回归：空 / 纯 trim 后空的 keyword 直接返回空集，
/// 不允许"匹配所有"造成无意义 bump。
#[test]
fn search_rejects_empty_keyword() {
    let db = make_db();
    let repo = PlanRepository::new(db.clone());
    repo.upsert(&sample_req("/tmp/a.md", "/proj/p"), 100)
        .unwrap();
    assert_eq!(repo.search(None, "/proj/p", "", 10).unwrap().len(), 0);
    assert_eq!(repo.search(None, "/proj/p", "   ", 10).unwrap().len(), 0);
}

#[test]
fn escape_like_replaces_wildcards() {
    assert_eq!(escape_like("ab"), "ab");
    assert_eq!(escape_like("a%b"), "a\\%b");
    assert_eq!(escape_like("a_b"), "a\\_b");
    assert_eq!(escape_like("a\\b"), "a\\\\b");
    assert_eq!(escape_like("%_\\"), "\\%\\_\\\\");
}

// 避免 unused import warning
#[allow(dead_code)]
fn _suppress() -> PathBuf {
    PathBuf::new()
}
