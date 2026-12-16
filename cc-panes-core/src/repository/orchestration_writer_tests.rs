use super::*;
use crate::repository::{TaskBindingRepository, WorkflowRepository};
use crate::services::TaskBindingService;
use serde_json::json;

#[test]
fn both_repositories_refuse_non_hosts_and_stale_terms_even_without_s4_enforcement() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let writer = OrchestrationWriter::managed(Path::new("unused"));
    let bindings = TaskBindingService::new(Arc::new(TaskBindingRepository::with_writer(
        db.clone(),
        writer.clone(),
    )));
    let workflow = WorkflowRepository::with_writer(db.clone(), writer.clone());
    let create = || {
        bindings.create(
            serde_json::from_value(json!({
                "title": "one", "projectPath": "/tmp/project", "sessionId": "term-a"
            }))
            .unwrap(),
        )
    };
    assert!(!writer.has_local_writer());
    assert!(create().is_err());
    assert!(workflow.approve("wf", 0, "now", "desktop").is_err());
    let set_term = |epoch: i64, owner: &str| {
        db.connection()
            .unwrap()
            .execute(
                "UPDATE orchestration_leases SET epoch=?1, owner_id=?2",
                rusqlite::params![epoch, owner],
            )
            .unwrap();
    };
    set_term(7, "a");
    writer
        .install(LeaseFence {
            epoch: 7,
            owner_id: "a".to_string(),
        })
        .unwrap();
    let id = create().unwrap().id;
    assert!(writer.has_local_writer());
    assert_eq!(workflow.approve("wf", 0, "now", "desktop"), Ok(false));

    for (epoch, owner) in [(7, "other"), (8, "a")] {
        set_term(epoch, owner);
        assert!(bindings.delete(&id).is_err());
        assert!(bindings.record_terminal_exit("term-a", 1).is_err());
        assert!(bindings.get(&id).unwrap().unwrap().exit_code.is_none());
        assert!(workflow.approve("wf", 0, "now", "desktop").is_err());
        assert!(workflow.claim_task("wf", 0, "task").is_err());
        assert!(writer
            .install(LeaseFence {
                epoch,
                owner_id: owner.into()
            })
            .is_err());
    }
}
