use super::*;
use cc_panes_core::repository::{Database, TaskBindingRepository};
use cc_panes_core::services::TaskBindingService;
use std::sync::Arc;

#[test]
fn reviewed_merge_rejects_drift_and_undo_preserves_history() {
    let tmp = tempfile::tempdir().unwrap();
    let main = tmp.path().join("base");
    let source = tmp.path().join("source");
    std::fs::create_dir(&main).unwrap();
    git(&main, &["init", "-b", "main"]).unwrap();
    git(&main, &["config", "user.name", "review-test"]).unwrap();
    git(&main, &["config", "user.email", "review@example.invalid"]).unwrap();
    git(&main, &["commit", "-m", "init", "--allow-empty"]).unwrap();
    let base = clean_head(&main).unwrap();
    git(
        &main,
        &["worktree", "add", "-b", "topic", source.to_str().unwrap()],
    )
    .unwrap();
    std::fs::write(source.join("new.txt"), "work").unwrap();
    git(&source, &["add", "new.txt"]).unwrap();
    git(&source, &["commit", "-m", "work"]).unwrap();
    let head = clean_head(&source).unwrap();
    let tree = git(&source, &["rev-parse", "HEAD^{tree}"]).unwrap();
    let db_path = tmp.path().join("data.db");
    let db = Arc::new(Database::new(db_path.clone()).unwrap());
    let service = TaskBindingService::new(Arc::new(TaskBindingRepository::new(db)));
    let leader = service
        .register_plan_leader(
            serde_json::from_value(json!({
                "planPath":"review.md","projectPath":main,"sessionId":"leader"
            }))
            .unwrap(),
        )
        .unwrap();
    let worker=service.register_plan_worker(serde_json::from_value(json!({
        "leaderId":leader.id,"projectPath":source,"sessionId":"review","workerKind":"reviewer"
    })).unwrap()).unwrap();
    assert!(approval(&db_path, &worker.id).is_err());
    let submit = |tree: &str| {
        service.update_returning_previous_report_revision(
            &worker.id,
            serde_json::from_value(
                json!({"status":"completed","completionSummary":"looks good",
        "metadata":{"codeReview":{"sessionId":"review","head":head,"tree":tree,"verdict":"approve"}}}),
            )
            .unwrap(),
        )
    };
    assert!(submit("bad").is_err());
    submit(&tree).unwrap();
    assert!(submit(&"a".repeat(40)).is_err());
    let mut review = approval(&db_path, &worker.id).unwrap();
    assert!(integrate(&main, &source, "stale", &review).is_err());
    review.tree = "a".repeat(40);
    assert!(integrate(&main, &source, &base, &review).is_err());
    review.tree = tree;
    let merged = integrate(&main, &source, &base, &review).unwrap();
    let merge = merged["merge"].as_str().unwrap();
    assert_eq!(
        std::fs::read_to_string(main.join("new.txt")).unwrap(),
        "work"
    );
    std::fs::write(main.join("local"), "preserve").unwrap();
    assert!(revert(&main, merge).is_err());
    std::fs::remove_file(main.join("local")).unwrap();
    revert(&main, merge).unwrap();
    assert!(!main.join("new.txt").exists());
    assert_eq!(git(&main, &["rev-parse", "HEAD^"]).unwrap(), merge);
}
