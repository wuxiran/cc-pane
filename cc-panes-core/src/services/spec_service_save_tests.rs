//! `save_spec_content` 不再吞掉元数据更新失败（Codex S2 审阅第 2 条）。

use super::*;
use crate::repository::{
    Database, FollowerOptions, HostPlatform, SpecRepository, TodoRepository, WhenOlder,
    LATEST_SCHEMA_VERSION,
};

fn service(db: Arc<Database>) -> SpecService {
    let todo = Arc::new(TodoService::new(Arc::new(TodoRepository::new(db.clone()))));
    SpecService::new(Arc::new(SpecRepository::new(db)), todo)
}

#[test]
fn save_content_reports_a_failed_metadata_update_and_leaves_the_file_alone() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project_dir = dir.path().join("project");
    std::fs::create_dir_all(&project_dir).expect("project");
    let project = project_dir.to_string_lossy().to_string();
    let db_path = dir.path().join("data.db");
    let writer = Arc::new(Database::new(db_path.clone()).expect("db"));
    let spec = service(writer.clone())
        .create_spec(CreateSpecRequest {
            project_path: project.clone(),
            title: "Save Probe".to_string(),
            tasks: None,
        })
        .expect("create");
    let file = project_dir
        .join(".ccpanes")
        .join("specs")
        .join(&spec.file_name);
    let before = std::fs::read_to_string(&file).expect("spec file");

    // 库比窗口新 → 只读 follower：元数据更新必失败。
    let read_only = Database::open_follower_with(
        &db_path,
        FollowerOptions {
            window: 1..=LATEST_SCHEMA_VERSION - 1,
            when_older: WhenOlder::Reject,
            platform: HostPlatform::default(),
        },
    )
    .expect("open read-only follower");
    assert!(read_only.is_read_only());
    let error = service(Arc::new(read_only.database))
        .save_spec_content(&project, &spec.id, "overwritten")
        .expect_err("metadata update failure must surface");
    assert!(error.message().contains("metadata"), "{}", error.message());
    assert_eq!(std::fs::read_to_string(&file).expect("spec file"), before);

    service(writer)
        .save_spec_content(&project, &spec.id, "saved")
        .expect("writable save");
    assert_eq!(std::fs::read_to_string(&file).expect("spec file"), "saved");
}
